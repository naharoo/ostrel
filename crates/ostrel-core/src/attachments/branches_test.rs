use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::types::{AttemptResult, CallState, Next};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock};
use ostrel_config::{ConfigDuration, HousekeepingConfig};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};
use ostrel_registry::latest_revisions::LatestRevisions;

use super::*;
use crate::attachments::{Attached, Finished, Waiting, gave_up};
use crate::call_authz::CallAuthz;
use crate::node_clock::NodeClock;
use crate::test_backend::{FailingMethod, FakeCall};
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
            waiting: polling_after_a_second()
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Call {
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
            waiting: polling_after_a_second()
        }
    );
    assert_eq!(
        the_calls(&fleet),
        vec![
            FakeCall::BranchResults {
                call_id: fleet.call_id
            },
            FakeCall::Call {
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
        .branch_results(&fleet.call_id)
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
                call_id: fleet.call_id
            },
            FakeCall::Call {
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
        ostrel_proto::identifiers::Ts::try_from(1_i64).expect("a microsecond is an instant"),
    );

    let polled = wake(&fleet, &past, &given(&[]))
        .await
        .expect("the wake is answered");

    assert_eq!(
        polled,
        Polled {
            branches: Vec::new(),
            waiting: Waiting::Answered(Finished::of_outcome(gave_up(fleet.call_id))),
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
async fn a_failed_read_of_the_branches_is_a_refusal_and_the_call_is_not_read() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    let attachment = the_broadcast(&fleet);
    fleet.backend.fail(FailingMethod::BranchResults, 1);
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
        vec![FakeCall::BranchResults {
            call_id: fleet.call_id
        }]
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
async fn a_failed_read_of_the_call_is_a_refusal_with_no_branch() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    fleet.backend.fail(FailingMethod::Call, 1);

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
    let attached = attachments(&node, &fleet.backend, &fleet.latest)
        .attach(
            &calling_client(),
            fleet.call_id,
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
    let attached = attachments(&node, &fixture.backend, &fixture.latest)
        .attach(
            &calling_client(),
            fixture.call_id,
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
