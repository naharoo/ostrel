use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::types::AttemptProgress;
use ostrel_backend::types::{AttemptResult, CallState, Next};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock};
use ostrel_config::{ConfigDuration, HousekeepingConfig};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, Executed, Outcome, OutcomeCode, Progress,
};
use ostrel_registry::latest_revisions::LatestRevisions;

use super::*;
use crate::attachments::{Attached, Finished, Waiting, gave_up};
use crate::call_authz::CallAuthz;
use crate::node_clock::NodeClock;
use crate::test_backend::{FailingMethod, FakeCall};
use crate::test_support::reported;
use crate::test_support::{
    BroadcastFixture, CallFixture, CallSettings, authz_defaults, calling_client, cel_compiler,
    listener, local_clock,
};

struct Node {
    clock: NodeClock,
    _local: Arc<ManualClock>,
    cel: CelCompiler,
    defaults: AuthzDefaultRules,
}

impl Node {
    async fn of(backend: &dyn Backend) -> Self {
        let local = local_clock();
        let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, backend)
            .await
            .expect("the fake Backend answers its time");
        Self {
            clock,
            _local: local,
            cel: cel_compiler(),
            defaults: authz_defaults(),
        }
    }

    /// A node whose clock waits on the runtime's paused time, so that a wait for a key is run through.
    async fn waiting_on_paused_time(backend: &dyn Backend) -> Self {
        let clock = NodeClock::sync(
            crate::test_support::auto_local_clock() as Arc<dyn Clock>,
            backend,
        )
        .await
        .expect("the fake Backend answers its time");
        Self {
            clock,
            _local: local_clock(),
            cel: cel_compiler(),
            defaults: authz_defaults(),
        }
    }
}

fn attachments<'a>(
    node: &'a Node,
    backend: &'a dyn Backend,
    fixture_latest: &'a LatestRevisions,
) -> Attachments<'a> {
    Attachments::new(
        backend,
        &node.clock,
        CallAuthz::new(fixture_latest, &node.cel, &node.defaults),
        &HousekeepingConfig {
            poll_interval: ConfigDuration::from_secs(1),
            ..HousekeepingConfig::default()
        },
    )
}

fn ok_outcome(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

async fn answer(fleet: &BroadcastFixture, group: &str, response: &'static [u8]) {
    fleet
        .backend
        .complete(
            &fleet.attempt(group, 1),
            AttemptResult::Ok {
                result: Bytes::from_static(response),
            },
            Next::Final,
        )
        .await
        .expect("the branch accepts its result");
}

fn given(groups: &[&str]) -> BTreeSet<String> {
    groups.iter().map(|group| (*group).to_owned()).collect()
}

fn cancelled(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::Unknown.into(),
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

fn polling_after_a_second() -> Waiting {
    Waiting::Poll {
        after: Duration::from_secs(1),
    }
}

async fn wake(
    fleet: &BroadcastFixture,
    attachment: &Attachment,
    given: &BTreeSet<String>,
) -> Result<Polled, CallRefused> {
    let node = Node::of(&fleet.backend).await;
    fleet.backend.take_calls();
    attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_branches(attachment, given)
        .await
}

fn the_broadcast(fleet: &BroadcastFixture) -> Attachment {
    Attachment::of_broadcast(fleet.call_id, fleet.deadline)
}

async fn ended_of(fleet: &BroadcastFixture, given: &BTreeSet<String>) -> Vec<BranchResult> {
    wake(fleet, &the_broadcast(fleet), given)
        .await
        .expect("the wake is answered")
        .branches
}

async fn the_branch(fleet: &BroadcastFixture, group: &str, response: &[u8]) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: fleet.branch(group).await.outcome,
        payload: response.to_vec(),
    }
}

fn the_calls(fleet: &BroadcastFixture) -> Vec<FakeCall> {
    fleet.backend.take_calls()
}

#[tokio::test]
async fn a_wake_of_a_unicast_call_reads_the_call_alone_and_reports_no_branch() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;
    fixture.backend.take_calls();

    let polled = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(
            &Attachment::new(fixture.call_id, fixture.deadline),
            &given(&[]),
        )
        .await
        .expect("a unicast call answers");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: polling_after_a_second(),
            progress: None,
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::CallStatus {
            call_id: fixture.call_id
        }],
        "the cost of a wake of a unicast call is the one read of the call, as it was before branches"
    );
}

#[tokio::test]
async fn a_wake_of_a_broadcast_reads_the_branches_and_then_the_call_once_and_reports_none_while_every_branch_runs()
 {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&[]))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: polling_after_a_second(),
            progress: None,
        }
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::BranchResults {
                call_id: fleet.call_id,
                excluded: given(&[]),
            },
            FakeCall::CallStatus {
                call_id: fleet.call_id
            },
        ],
        "one read more than a unicast wake, and the branches before the call, so a decision that lands \
         between the reads is seen by the read of the call"
    );
}

#[tokio::test]
async fn a_branch_that_ended_is_reported_with_its_response_and_the_one_that_runs_is_not() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "us", b"us-response").await;

    let ended = ended_of(&fleet, &given(&[])).await;

    assert_eq!(ended, vec![the_branch(&fleet, "us", b"us-response").await]);
    assert_eq!(
        ended[0].outcome.as_ref().map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::Ok))
    );
}

#[tokio::test]
async fn the_ended_branches_come_in_the_order_of_the_dispatch_whatever_the_order_of_their_names_and_ends()
 {
    let fleet =
        BroadcastFixture::running_in(&["us", "eu", "ap"], CallSettings::default(), |_policy| {})
            .await;
    answer(&fleet, "ap", b"a").await;
    answer(&fleet, "eu", b"e").await;
    answer(&fleet, "us", b"u").await;

    let ended = ended_of(&fleet, &given(&[])).await;

    assert_eq!(
        ended,
        vec![
            the_branch(&fleet, "us", b"u").await,
            the_branch(&fleet, "eu", b"e").await,
            the_branch(&fleet, "ap", b"a").await,
        ]
    );
}

#[tokio::test]
async fn a_branch_the_party_was_given_is_not_reported_again_and_the_others_are() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    answer(&fleet, "us", b"u").await;

    assert_eq!(
        ended_of(&fleet, &given(&["eu"])).await,
        vec![the_branch(&fleet, "us", b"u").await]
    );
    assert_eq!(ended_of(&fleet, &given(&["eu", "us"])).await, Vec::new());
    assert_eq!(
        ended_of(&fleet, &given(&["ap"])).await.len(),
        2,
        "a group that is not a branch of the call hides none of them"
    );
}

#[tokio::test]
async fn a_decided_broadcast_answers_with_every_branch_the_party_was_not_given_in_the_order_of_the_dispatch()
 {
    let fleet =
        BroadcastFixture::running_in(&["us", "eu", "ap"], CallSettings::default(), |_policy| {})
            .await;
    answer(&fleet, "eu", b"e").await;
    fleet.backend.decide(
        fleet.call_id,
        ok_outcome(fleet.call_id),
        &cancelled(fleet.call_id),
    );
    let snapshot = fleet
        .backend
        .branch_results(&fleet.call_id, &given(&[]))
        .await
        .expect("the snapshot is read")
        .expect("the call is held");
    fleet.backend.take_calls();

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&["eu"]))
        .await
        .expect("the wake is answered");

    let Waiting::Answered(finished) = polled.waiting else {
        panic!("a decided Broadcast answers at once: {polled:?}");
    };
    assert_eq!(
        finished.branches, snapshot,
        "Final carries the decided snapshot"
    );
    assert_eq!(
        polled.branches,
        vec![snapshot[0].clone(), snapshot[2].clone()],
        "the branches not yet given, from the snapshot Final is built from: the stopping ones with the \
         outcome the decision fixed"
    );
    assert_eq!(
        polled.branches[0]
            .outcome
            .as_ref()
            .map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::Cancelled))
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::BranchResults {
                call_id: fleet.call_id,
                excluded: given(&["eu"]),
            },
            FakeCall::CallStatus {
                call_id: fleet.call_id
            },
        ],
        "the frames come from the read of the call that answered, not from a third read"
    );
}

#[tokio::test]
async fn a_party_that_was_given_every_branch_gets_none_at_the_decision() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    answer(&fleet, "us", b"u").await;
    fleet.backend.decide(
        fleet.call_id,
        ok_outcome(fleet.call_id),
        &cancelled(fleet.call_id),
    );

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&["eu", "us"]))
        .await
        .expect("the wake is answered");

    assert_eq!(polled.branches, Vec::new());
    assert!(matches!(polled.waiting, Waiting::Answered(_)), "{polled:?}");
}

#[tokio::test]
async fn a_decision_that_lands_between_the_read_of_the_branches_and_the_read_of_the_call_drops_the_stale_list()
 {
    let fleet =
        BroadcastFixture::running_in(&["us", "eu"], CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    let gate = fleet.backend.hold_next_branch_read();
    let attachment = the_broadcast(&fleet);
    let attachments = attachments(&node, &fleet.backend, &fleet.latest);
    let nothing_given = given(&[]);

    let (polled, ()) = tokio::join!(
        attachments.poll_with_branches(&attachment, &nothing_given),
        async {
            gate.entered().await;
            fleet.backend.decide(
                fleet.call_id,
                ok_outcome(fleet.call_id),
                &cancelled(fleet.call_id),
            );
            gate.release();
        }
    );

    let polled = polled.expect("the wake is answered");
    let Waiting::Answered(finished) = polled.waiting else {
        panic!("the read of the call found the decision: {polled:?}");
    };
    assert_eq!(finished.branches.len(), 2);
    assert_eq!(
        polled.branches, finished.branches,
        "not the one branch of the stale list: every branch of the snapshot Final carries, in dispatch order"
    );
    assert_eq!(polled.branches[0].group, "us");
}

#[tokio::test]
async fn the_frames_owed_at_the_decision_follow_the_dispatch_and_not_the_order_the_branches_ended_in()
 {
    let fleet = BroadcastFixture::running_in(
        &["us", "eu", "ap", "jp"],
        CallSettings::default(),
        |_policy| {},
    )
    .await;
    answer(&fleet, "ap", b"a").await;
    answer(&fleet, "us", b"u").await;
    fleet.backend.decide(
        fleet.call_id,
        ok_outcome(fleet.call_id),
        &cancelled(fleet.call_id),
    );

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&["ap"]))
        .await
        .expect("the wake is answered");

    let Waiting::Answered(finished) = polled.waiting else {
        panic!("the decided call answers at once: {polled:?}");
    };
    assert_eq!(
        finished
            .branches
            .iter()
            .map(|branch| branch.group.as_str())
            .collect::<Vec<_>>(),
        ["us", "eu", "ap", "jp"],
        "the snapshot Final carries is in the order of the dispatch"
    );
    assert_eq!(
        polled
            .branches
            .iter()
            .map(|branch| branch.group.as_str())
            .collect::<Vec<_>>(),
        ["us", "eu", "jp"],
        "the branches not yet given follow in that order, the one that ended before the decision once, and \
         neither alphabetically nor in the order of the ends"
    );
}

#[tokio::test]
async fn a_call_that_vanishes_between_the_two_reads_is_refused_with_no_branch() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    let gate = fleet.backend.hold_next_branch_read();
    let attachment = the_broadcast(&fleet);
    let attachments = attachments(&node, &fleet.backend, &fleet.latest);
    let nothing_given = given(&[]);

    let (polled, ()) = tokio::join!(
        attachments.poll_with_branches(&attachment, &nothing_given),
        async {
            gate.entered().await;
            fleet.backend.lose_record(fleet.call_id);
            gate.release();
        }
    );

    assert_eq!(
        polled,
        Err(CallRefused::NotFound {
            call_id: fleet.call_id
        })
    );
}

#[tokio::test]
async fn a_party_past_its_own_deadline_gets_no_branch_though_branches_ended() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let past = Attachment::of_broadcast(
        fleet.call_id,
        Ts::try_from(1_i64).expect("a microsecond is an instant"),
    );

    let polled = wake(&fleet, &past, &given(&[]))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: Waiting::Answered(Finished::of_outcome(gave_up(fleet.call_id, 2))),
            progress: None,
        },
        "the give-up is the whole answer: no frame precedes its `Final`"
    );
}

#[tokio::test]
async fn a_call_that_finished_and_kept_no_result_is_refused_with_no_branch() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let mut record = fleet.record().await;
    record.state = CallState::Completed;
    record.outcome = Some(ok_outcome(fleet.call_id));
    fleet.backend.set_record(fleet.call_id, record);

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&[])).await;

    assert_eq!(
        polled,
        Err(CallRefused::ResultExpired {
            call_id: fleet.call_id,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 1,
        })
    );
}

#[tokio::test]
async fn a_call_the_backend_no_longer_holds_is_refused_after_the_read_of_its_branches() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    let unknown = CallId::generate();

    let polled = wake(
        &fleet,
        &Attachment::of_broadcast(unknown, fleet.deadline),
        &given(&[]),
    )
    .await;

    assert_eq!(polled, Err(CallRefused::NotFound { call_id: unknown }));
}

#[tokio::test]
async fn a_read_of_the_branches_that_failed_twice_is_a_refusal_and_the_call_is_not_read() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    let attachment = the_broadcast(&fleet);
    fleet.backend.fail(FailingMethod::BranchResults, 2);
    fleet.backend.take_calls();

    let refused = attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_branches(&attachment, &given(&[]))
        .await
        .expect_err("the Backend failed the read");

    assert!(
        matches!(
            refused,
            CallRefused::Backend(BackendError::NotExecuted { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::BranchResults {
                call_id: fleet.call_id,
                excluded: given(&[]),
            };
            2
        ],
        "the read of the branches was made twice, and the call was not read"
    );
    assert_eq!(
        attachments(&node, &fleet.backend, &fleet.latest)
            .poll_with_branches(&attachment, &given(&[]))
            .await
            .expect("the next wake is answered")
            .branches
            .len(),
        1
    );
}

#[tokio::test]
async fn a_read_of_the_call_that_failed_twice_is_a_refusal_with_no_branch() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    fleet.backend.fail(FailingMethod::CallStatus, 2);

    let refused = attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_branches(&the_broadcast(&fleet), &given(&[]))
        .await
        .expect_err("the Backend failed the read");

    assert!(
        matches!(
            refused,
            CallRefused::Backend(BackendError::NotExecuted { .. })
        ),
        "{refused:?}"
    );
}

#[test]
fn the_branches_of_a_finished_call_the_party_was_not_given_keep_the_order_they_carry() {
    let branch = |group: &str| BranchResult {
        group: group.to_owned(),
        outcome: None,
        payload: group.as_bytes().to_vec(),
    };
    let finished = Finished {
        outcome: Outcome::default(),
        response: Bytes::new(),
        branches: vec![branch("us"), branch("eu"), branch("ap")],
    };

    assert_eq!(
        finished.unsent_branches(&given(&["eu"])),
        vec![branch("us"), branch("ap")]
    );
    assert_eq!(finished.unsent_branches(&given(&[])), finished.branches);
    assert_eq!(
        finished.unsent_branches(&given(&["us", "eu", "ap"])),
        Vec::new()
    );
}

#[tokio::test]
async fn an_attach_to_a_call_in_progress_knows_whether_it_is_a_broadcast_from_the_record_it_read() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    let node = Node::of(&fleet.backend).await;
    let (attached, _trace) = attachments(&node, &fleet.backend, &fleet.latest)
        .attach(
            &calling_client(),
            fleet.call_id,
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the Broadcast takes an attachment");
    assert_eq!(
        attached,
        Attached::Waiting(Attachment::of_broadcast(fleet.call_id, fleet.deadline))
    );

    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;
    fixture.backend.take_calls();
    let (attached, _trace) = attachments(&node, &fixture.backend, &fixture.latest)
        .attach(
            &calling_client(),
            fixture.call_id,
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the unicast call takes an attachment");
    assert_eq!(
        attached,
        Attached::Waiting(Attachment::new(fixture.call_id, fixture.deadline))
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Call {
            call_id: fixture.call_id
        }],
        "knowing the dispatch costs no read"
    );
}

#[tokio::test]
async fn a_joined_caller_is_sent_the_branches_of_a_broadcast_it_learns_from_its_own_first_read() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "us", b"us-response").await;

    let polled = wake(
        &fleet,
        &Attachment::joined(fleet.call_id, fleet.deadline),
        &given(&[]),
    )
    .await
    .expect("the wake is answered");

    assert_eq!(
        polled.branches,
        vec![the_branch(&fleet, "us", b"us-response").await]
    );
}

#[tokio::test]
async fn a_wake_of_a_joined_caller_reads_the_call_to_learn_its_kind_before_the_branches_and_the_call()
 {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;

    let polled = wake(
        &fleet,
        &Attachment::joined(fleet.call_id, fleet.deadline),
        &given(&[]),
    )
    .await
    .expect("the wake is answered");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: polling_after_a_second(),
            progress: None,
        }
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::CallStatus {
                call_id: fleet.call_id
            },
            FakeCall::BranchResults {
                call_id: fleet.call_id,
                excluded: given(&[]),
            },
            FakeCall::CallStatus {
                call_id: fleet.call_id
            },
        ],
        "one read of the call more than the wake of an attachment that knows its kind"
    );
}

#[tokio::test]
async fn a_joined_caller_of_a_unicast_call_is_sent_no_branch_and_no_branch_is_read() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;
    fixture.backend.take_calls();

    let polled = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(
            &Attachment::joined(fixture.call_id, fixture.deadline),
            &given(&[]),
        )
        .await
        .expect("a unicast call answers");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: polling_after_a_second(),
            progress: None,
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::CallStatus {
                call_id: fixture.call_id
            },
            FakeCall::CallStatus {
                call_id: fixture.call_id
            },
        ]
    );
}

#[tokio::test]
async fn a_joined_caller_whose_first_read_finds_no_record_is_refused_not_found() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    fleet.backend.lose_record(fleet.call_id);

    let refused = wake(
        &fleet,
        &Attachment::joined(fleet.call_id, fleet.deadline),
        &given(&[]),
    )
    .await;

    assert_eq!(
        refused,
        Err(CallRefused::NotFound {
            call_id: fleet.call_id
        })
    );
    assert_eq!(
        the_calls(&fleet),
        vec![FakeCall::CallStatus {
            call_id: fleet.call_id
        }]
    );
}

#[tokio::test]
async fn a_joined_caller_whose_first_read_fails_twice_is_refused_with_the_failure() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    let node = Node::of(&fleet.backend).await;
    fleet.backend.fail(FailingMethod::CallStatus, 2);
    fleet.backend.take_calls();

    let refused = attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_branches(
            &Attachment::joined(fleet.call_id, fleet.deadline),
            &given(&[]),
        )
        .await;

    assert!(
        matches!(refused, Err(CallRefused::Backend(_))),
        "{refused:?}"
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::CallStatus {
                call_id: fleet.call_id
            };
            2
        ],
        "the call was read twice and no branch is read until the call is known to be a Broadcast"
    );
}

fn a_report(percent: Option<u32>, message: &str) -> Progress {
    Progress {
        percent,
        message: message.to_owned(),
        at: None,
    }
}

/// The report as the call's record holds it once the Backend recorded it at `at`.
fn stamped(report: Progress, at: Ts) -> Progress {
    Progress {
        at: Some(at.into()),
        ..report
    }
}

async fn report_of_unicast(fixture: &CallFixture, progress: Option<Progress>) {
    fixture
        .backend
        .progress(&[AttemptProgress {
            attempt_ref: fixture.attempt.clone(),
            session_id: fixture.session.clone(),
            node_id: fixture.node_id,
            lease_ttl: Duration::from_secs(60),
            progress: progress.map(reported),
        }])
        .await
        .expect("the responder's heartbeat is accepted");
}

async fn report_of_branch(fleet: &BroadcastFixture, group: &str, progress: Option<Progress>) {
    fleet
        .backend
        .progress(&[AttemptProgress {
            attempt_ref: fleet.attempt(group, 1),
            session_id: BroadcastFixture::session(group),
            node_id: ostrel_gateway_proto::identifiers::NodeId::generate(),
            lease_ttl: Duration::from_secs(60),
            progress: progress.map(reported),
        }])
        .await
        .expect("the responder's heartbeat is accepted");
}

#[tokio::test]
async fn a_wake_names_the_groups_the_party_has_and_is_sent_only_the_branches_that_ended_since() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    answer(&fleet, "us", b"u").await;
    let after_eu = vec![
        fleet
            .backend
            .branch_results(&fleet.call_id, &given(&["eu"]))
            .await
            .expect("the read is answered")
            .expect("the call is held")
            .remove(0),
    ];

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&["eu"]))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled.branches, after_eu,
        "the party that has eu is sent us and nothing it has"
    );
    assert_eq!(
        polled
            .branches
            .iter()
            .map(|b| b.group.as_str())
            .collect::<Vec<_>>(),
        vec!["us"]
    );
    assert_eq!(
        the_calls(&fleet).first(),
        Some(&FakeCall::BranchResults {
            call_id: fleet.call_id,
            excluded: given(&["eu"]),
        }),
        "the read names the groups the party has, so the Backend returns no payload of them"
    );
}

#[tokio::test]
async fn a_wake_of_a_broadcast_carries_the_latest_report_of_its_call_from_the_same_two_reads() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    report_of_branch(&fleet, "eu", Some(a_report(Some(10), "eu"))).await;
    report_of_branch(&fleet, "us", Some(a_report(Some(20), "us"))).await;

    let polled = wake(&fleet, &the_broadcast(&fleet), &given(&[]))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled.progress.map(|reported| reported.report),
        Some(stamped(a_report(Some(20), "us"), fleet.clock.now())),
        "the record holds one latest report for the call, whichever branch sent it"
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::BranchResults {
                call_id: fleet.call_id,
                excluded: given(&[]),
            },
            FakeCall::CallStatus {
                call_id: fleet.call_id
            },
        ]
    );
}

#[tokio::test]
async fn a_wake_of_a_unicast_call_carries_the_report_its_record_holds_with_the_time_of_the_read_and_costs_no_read_more()
 {
    let fixture = CallFixture::running(CallSettings::default()).await;
    report_of_unicast(&fixture, Some(a_report(Some(40), "exporting"))).await;
    let node = Node::of(&fixture.backend).await;
    fixture.backend.take_calls();

    let polled = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(
            &Attachment::new(fixture.call_id, fixture.deadline),
            &given(&[]),
        )
        .await
        .expect("a unicast call answers");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: polling_after_a_second(),
            progress: Some(Reported {
                report: stamped(a_report(Some(40), "exporting"), fixture.clock.now()),
                read_at: node.clock.backend_now().expect("backend time is in range"),
            }),
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::CallStatus {
            call_id: fixture.call_id
        }],
        "the report comes from the read of the call the wake already makes"
    );
}

#[tokio::test]
async fn a_caller_that_joined_a_call_has_the_kind_of_the_call_read_once_for_all_its_polls() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;
    let joined = Attachment::joined(fixture.call_id, fixture.deadline);
    let later_poll_of_the_party = joined.clone();
    fixture.backend.take_calls();

    for attachment in [&joined, &later_poll_of_the_party] {
        attachments(&node, &fixture.backend, &fixture.latest)
            .poll_with_branches(attachment, &given(&[]))
            .await
            .expect("a unicast call answers");
    }

    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::CallStatus {
                call_id: fixture.call_id
            };
            3
        ],
        "the first poll reads the call for its kind and for its answer, the second only for its answer"
    );
}

#[tokio::test]
async fn a_caller_that_joined_a_broadcast_has_its_branches_read_by_every_poll_and_the_kind_read_once()
 {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    let joined = Attachment::joined(fleet.call_id, fleet.deadline);
    let later_poll_of_the_party = joined.clone();
    fleet.backend.take_calls();

    let first = attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_branches(&joined, &given(&[]))
        .await
        .expect("the call answers");
    let second = attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_branches(&later_poll_of_the_party, &given(&[]))
        .await
        .expect("the call answers");

    let reads_of_the_call = the_calls(&fleet)
        .into_iter()
        .filter(|call| matches!(call, FakeCall::CallStatus { .. }))
        .count();
    assert_eq!(
        (
            first.branches.len(),
            second.branches.len(),
            reads_of_the_call
        ),
        (1, 1, 3),
        "the first poll reads the call for its kind and for its answer, the second only for its answer"
    );
}

#[tokio::test]
async fn a_wake_carries_no_report_for_a_call_that_reported_none_or_whose_heartbeats_carried_none() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;
    let unicast = Attachment::new(fixture.call_id, fixture.deadline);
    let before = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(&unicast, &given(&[]))
        .await
        .expect("a unicast call answers");
    report_of_unicast(&fixture, None).await;
    let after_a_heartbeat = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(&unicast, &given(&[]))
        .await
        .expect("a unicast call answers");

    assert_eq!(before.progress, None);
    assert_eq!(after_a_heartbeat.progress, None);
}

#[tokio::test]
async fn a_report_with_no_percent_with_zero_with_one_hundred_and_with_an_empty_message_is_carried_unchanged()
 {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;
    let unicast = Attachment::new(fixture.call_id, fixture.deadline);

    for sent in [
        a_report(None, "no percent"),
        a_report(Some(0), ""),
        a_report(Some(100), "done"),
    ] {
        report_of_unicast(&fixture, Some(sent.clone())).await;
        let polled = attachments(&node, &fixture.backend, &fixture.latest)
            .poll_with_branches(&unicast, &given(&[]))
            .await
            .expect("a unicast call answers");
        assert_eq!(
            polled.progress.map(|reported| reported.report),
            Some(stamped(sent, fixture.clock.now()))
        );
    }
}

#[tokio::test]
async fn a_wake_that_the_call_answers_carries_no_report_though_its_record_keeps_one() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    report_of_unicast(&fixture, Some(a_report(Some(90), "almost"))).await;
    fixture
        .backend
        .complete(
            &fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"done"),
            },
            Next::Final,
        )
        .await
        .expect("the attempt accepts its result");
    let node = Node::of(&fixture.backend).await;

    let polled = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(
            &Attachment::new(fixture.call_id, fixture.deadline),
            &given(&[]),
        )
        .await
        .expect("the call answers");

    assert!(matches!(polled.waiting, Waiting::Answered(_)), "{polled:?}");
    assert_eq!(polled.progress, None, "the `Final` frame follows no report");
}

#[tokio::test]
async fn a_party_past_its_own_deadline_gets_no_report_though_its_record_holds_one() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    report_of_unicast(&fixture, Some(a_report(Some(50), "half"))).await;
    let node = Node::of(&fixture.backend).await;
    let impatient = Attachment::new(
        fixture.call_id,
        Ts::try_from(1_i64).expect("a microsecond is an instant"),
    );

    let polled = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_branches(&impatient, &given(&[]))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: Waiting::Answered(Finished::of_outcome(gave_up(fixture.call_id, 1))),
            progress: None,
        }
    );
}

async fn wake_for_progress(
    fleet: &BroadcastFixture,
    attachment: &Attachment,
) -> Result<Polled, CallRefused> {
    let node = Node::of(&fleet.backend).await;
    fleet.backend.take_calls();
    attachments(&node, &fleet.backend, &fleet.latest)
        .poll_with_progress(attachment)
        .await
}

#[tokio::test]
async fn a_wake_for_progress_of_a_unicast_call_reads_the_call_alone_and_carries_its_report() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    report_of_unicast(&fixture, Some(a_report(Some(40), "exporting"))).await;
    let node = Node::of(&fixture.backend).await;
    fixture.backend.take_calls();

    let polled = attachments(&node, &fixture.backend, &fixture.latest)
        .poll_with_progress(&Attachment::new(fixture.call_id, fixture.deadline))
        .await
        .expect("a unicast call answers");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: polling_after_a_second(),
            progress: Some(Reported {
                report: stamped(a_report(Some(40), "exporting"), fixture.clock.now()),
                read_at: node.clock.backend_now().expect("backend time is in range"),
            }),
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::CallStatus {
            call_id: fixture.call_id
        }]
    );
}

#[tokio::test]
async fn a_wake_for_progress_of_a_broadcast_reads_the_call_alone_and_reports_no_branch_though_one_ended()
 {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    report_of_branch(&fleet, "us", Some(a_report(Some(20), "us"))).await;

    let polled = wake_for_progress(&fleet, &the_broadcast(&fleet))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled.branches,
        Vec::new(),
        "a stream that is sent progress alone is sent no branch"
    );
    assert_eq!(polled.waiting, polling_after_a_second());
    assert_eq!(
        polled.progress.map(|reported| reported.report),
        Some(stamped(a_report(Some(20), "us"), fleet.clock.now()))
    );
    assert_eq!(
        the_calls(&fleet),
        vec![FakeCall::CallStatus {
            call_id: fleet.call_id
        }],
        "the read of the branches is not made"
    );
}

#[tokio::test]
async fn a_wake_for_progress_of_a_decided_broadcast_answers_with_the_decided_snapshot_and_no_branch_read()
 {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    fleet.backend.decide(
        fleet.call_id,
        ok_outcome(fleet.call_id),
        &cancelled(fleet.call_id),
    );
    let snapshot = fleet
        .backend
        .branch_results(&fleet.call_id, &given(&[]))
        .await
        .expect("the snapshot is read")
        .expect("the call is held");

    let polled = wake_for_progress(&fleet, &the_broadcast(&fleet))
        .await
        .expect("the wake is answered");

    let Waiting::Answered(finished) = polled.waiting else {
        panic!("a decided Broadcast answers at once");
    };
    assert_eq!(finished.branches, snapshot);
    assert_eq!(polled.branches, Vec::new());
    assert_eq!(polled.progress, None);
    assert_eq!(
        the_calls(&fleet),
        vec![FakeCall::CallStatus {
            call_id: fleet.call_id
        }]
    );
}

#[tokio::test]
async fn a_wake_for_progress_of_a_call_the_backend_does_not_hold_or_fails_to_read_is_refused() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    let unknown = CallId::generate();

    let missing =
        wake_for_progress(&fleet, &Attachment::of_broadcast(unknown, fleet.deadline)).await;
    fleet.backend.fail(FailingMethod::CallStatus, 2);
    let failed = wake_for_progress(&fleet, &the_broadcast(&fleet)).await;

    assert_eq!(missing, Err(CallRefused::NotFound { call_id: unknown }));
    assert!(
        matches!(
            failed,
            Err(CallRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{failed:?}"
    );
}

mod opened_branches {
    use ostrel_crypto::Purpose;

    use super::*;
    use crate::payload_seal::Place;
    use crate::test_seal::{SealRig, seal_rig};

    const EU: &[u8] = b"the eu response marker";
    const US: &[u8] = b"the us response marker";

    async fn encrypting_broadcast() -> BroadcastFixture {
        BroadcastFixture::running(CallSettings::default(), |policy| {
            policy.encrypt_payloads = true;
        })
        .await
    }

    async fn sealed(rig: &SealRig, call_id: CallId, plain: &[u8]) -> Bytes {
        let call_id = call_id.to_string();
        rig.seal
            .seal(
                true,
                &Place {
                    call_id: &call_id,
                    op_id: crate::test_support::CREATE,
                    tenant: "",
                    purpose: Purpose::Result,
                    seq: 0,
                },
                Bytes::copy_from_slice(plain),
            )
            .await
            .expect("the field seals")
    }

    async fn branch_answers(fleet: &BroadcastFixture, rig: &SealRig, group: &str, plain: &[u8]) {
        let result = sealed(rig, fleet.call_id, plain).await;
        fleet
            .backend
            .complete(
                &fleet.attempt(group, 1),
                AttemptResult::Ok { result },
                Next::Final,
            )
            .await
            .expect("the branch accepts its result");
    }

    async fn woken(fleet: &BroadcastFixture, rig: &SealRig, given: &BTreeSet<String>) -> Polled {
        let node = Node::of(&fleet.backend).await;
        fleet.backend.take_calls();
        attachments(&node, &fleet.backend, &fleet.latest)
            .opening_by(Arc::clone(&rig.seal))
            .poll_with_branches(&the_broadcast(fleet), given)
            .await
            .expect("the wake is answered")
    }

    #[tokio::test]
    async fn a_branch_that_ended_while_the_call_runs_is_sent_opened() {
        let rig = seal_rig();
        let fleet = encrypting_broadcast().await;
        branch_answers(&fleet, &rig, "eu", EU).await;

        let polled = woken(&fleet, &rig, &given(&[])).await;

        assert_eq!(polled.branches, vec![the_branch(&fleet, "eu", EU).await]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_branch_whose_key_comes_late_is_sent_opened() {
        let sealing = seal_rig();
        let reading = crate::test_seal::reading_rig(&sealing);
        reading.provider.fail_next_unwraps([
            ostrel_crypto::ProviderError::Unavailable {
                reason: "no route".to_owned(),
            },
            ostrel_crypto::ProviderError::Unavailable {
                reason: "no route".to_owned(),
            },
        ]);
        let fleet = encrypting_broadcast().await;
        branch_answers(&fleet, &sealing, "eu", EU).await;
        let node = Node::waiting_on_paused_time(&fleet.backend).await;
        fleet.backend.take_calls();

        let polled = attachments(&node, &fleet.backend, &fleet.latest)
            .opening_by(Arc::clone(&reading.seal))
            .poll_with_branches(&the_broadcast(&fleet), &given(&[]))
            .await
            .expect("the wake is answered");

        assert_eq!(polled.branches, vec![the_branch(&fleet, "eu", EU).await]);
        assert_eq!(reading.provider.unwrapped(), 3);
    }

    #[tokio::test]
    async fn the_branches_of_the_answer_are_opened() {
        let rig = seal_rig();
        let fleet = encrypting_broadcast().await;
        branch_answers(&fleet, &rig, "eu", EU).await;
        branch_answers(&fleet, &rig, "us", US).await;
        fleet.backend.decide(
            fleet.call_id,
            ok_outcome(fleet.call_id),
            &cancelled(fleet.call_id),
        );

        let polled = woken(&fleet, &rig, &given(&[])).await;

        let Waiting::Answered(finished) = polled.waiting else {
            panic!("both branches ended: {:?}", polled.waiting);
        };
        assert_eq!(
            finished.branches,
            vec![
                the_branch(&fleet, "eu", EU).await,
                the_branch(&fleet, "us", US).await
            ]
        );
        assert_eq!(polled.branches, finished.branches);
    }

    #[tokio::test]
    async fn a_branch_sealed_for_another_call_is_sent_with_no_payload_and_a_corrupt_outcome() {
        let rig = seal_rig();
        let fleet = encrypting_broadcast().await;
        let result = sealed(&rig, CallId::generate(), EU).await;
        fleet
            .backend
            .complete(
                &fleet.attempt("eu", 1),
                AttemptResult::Ok { result },
                Next::Final,
            )
            .await
            .expect("the branch accepts its result");

        let polled = woken(&fleet, &rig, &given(&[])).await;

        let branch = polled.branches.first().expect("the branch ended");
        assert_eq!(branch.group, "eu");
        assert_eq!(branch.payload, Vec::<u8>::new());
        assert_eq!(
            branch
                .outcome
                .as_ref()
                .map(|outcome| (outcome.code(), outcome.detail_code.as_str())),
            Some((OutcomeCode::Internal, "PAYLOAD_CORRUPT"))
        );
    }
}
