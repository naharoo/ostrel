use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::types::{AttemptResult, CallState, DecidedOutcome, Next};
use ostrel_backend::{Backend, BackendError, Clock, ManualClock};
use ostrel_config::{ConfigDuration, HousekeepingConfig};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};
use ostrel_registry::latest_revisions::LatestRevisions;

use super::*;
use crate::call_authz::CallAuthz;
use crate::node_clock::NodeClock;
use crate::test_backend::{FailingMethod, FakeCall};
use crate::test_support::{
    BroadcastFixture, CallFixture, CallSettings, authz_defaults, cel_compiler, local_clock,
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

async fn ended_of(fleet: &BroadcastFixture, given: &BTreeSet<String>) -> Vec<BranchResult> {
    let node = Node::of(&fleet.backend).await;
    fleet.backend.take_calls();
    attachments(&node, &fleet.backend, &fleet.latest)
        .ended_branches(&Attachment::new(fleet.call_id, fleet.deadline), given)
        .await
        .expect("the read of the ended branches is answered")
}

async fn the_branch(fleet: &BroadcastFixture, group: &str, response: &[u8]) -> BranchResult {
    BranchResult {
        group: group.to_owned(),
        outcome: fleet.branch(group).await.outcome,
        payload: response.to_vec(),
    }
}

#[tokio::test]
async fn no_branch_is_reported_while_every_branch_runs_and_the_branches_are_read_before_the_call() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;

    let ended = ended_of(&fleet, &given(&[])).await;

    assert_eq!(ended, Vec::new());
    assert_eq!(
        fleet.backend.take_calls(),
        vec![
            FakeCall::BranchResults {
                call_id: fleet.call_id
            },
            FakeCall::Call {
                call_id: fleet.call_id
            },
        ],
        "the branches are read first and the call after, so a decision that lands between the two reads \
         drops them and never lets a branch frame follow it"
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
async fn the_ended_branches_come_in_the_order_of_the_dispatch_whatever_the_order_of_their_ends() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "us", b"u").await;
    answer(&fleet, "eu", b"e").await;

    let ended = ended_of(&fleet, &given(&[])).await;

    assert_eq!(
        ended,
        vec![
            the_branch(&fleet, "eu", b"e").await,
            the_branch(&fleet, "us", b"u").await,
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
async fn no_branch_is_reported_once_the_outcome_is_decided_though_branches_have_ended() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let mut record = fleet.record().await;
    record.decided_outcome = Some(DecidedOutcome {
        outcome: ok_outcome(fleet.call_id),
        branches: vec![the_branch(&fleet, "eu", b"e").await],
    });
    fleet.backend.set_record(fleet.call_id, record);

    assert_eq!(ended_of(&fleet, &given(&[])).await, Vec::new());
}

#[tokio::test]
async fn no_branch_is_reported_once_the_call_completed() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let mut record = fleet.record().await;
    record.state = CallState::Completed;
    record.outcome = Some(ok_outcome(fleet.call_id));
    fleet.backend.set_record(fleet.call_id, record);

    assert_eq!(ended_of(&fleet, &given(&[])).await, Vec::new());
}

#[tokio::test]
async fn a_unicast_call_has_no_branch_to_report() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let node = Node::of(&fixture.backend).await;

    let ended = attachments(&node, &fixture.backend, &fixture.latest)
        .ended_branches(
            &Attachment::new(fixture.call_id, fixture.deadline),
            &given(&[]),
        )
        .await
        .expect("a unicast call answers");

    assert_eq!(ended, Vec::new());
}

#[tokio::test]
async fn a_call_the_backend_no_longer_holds_reports_nothing_and_leaves_the_refusal_to_the_poll() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    let node = Node::of(&fleet.backend).await;
    let unknown = CallId::generate();
    fleet.backend.take_calls();

    let ended = attachments(&node, &fleet.backend, &fleet.latest)
        .ended_branches(&Attachment::new(unknown, fleet.deadline), &given(&[]))
        .await
        .expect("a call that expired reports no branch");

    assert_eq!(ended, Vec::new());
    assert_eq!(
        fleet.backend.take_calls(),
        vec![FakeCall::BranchResults { call_id: unknown }],
        "an unknown call is not read as a record"
    );
}

#[tokio::test]
async fn a_failed_read_of_the_branches_or_of_the_call_is_the_refusal_a_failed_poll_is() {
    let fleet = BroadcastFixture::running(CallSettings::default(), |_policy| {}).await;
    answer(&fleet, "eu", b"e").await;
    let node = Node::of(&fleet.backend).await;
    let attachment = Attachment::new(fleet.call_id, fleet.deadline);

    for method in [FailingMethod::BranchResults, FailingMethod::Call] {
        fleet.backend.fail(method, 1);
        let refused = attachments(&node, &fleet.backend, &fleet.latest)
            .ended_branches(&attachment, &given(&[]))
            .await
            .expect_err("the Backend failed the read");
        assert!(
            matches!(
                refused,
                CallRefused::Backend(BackendError::NotExecuted { .. })
            ),
            "{method:?}: {refused:?}"
        );
    }
    assert_eq!(
        attachments(&node, &fleet.backend, &fleet.latest)
            .ended_branches(&attachment, &given(&[]))
            .await
            .expect("the next read is answered")
            .len(),
        1
    );
}
