use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    AttemptResult, BranchRecord, CallRecord, CallState, CancelReason, DecidedOutcome, ExpiryKind,
    Next, Resolve, ResolveReason, ResolveTarget, Transition, TtlError,
};
use ostrel_backend::{BackendError, Clock, ManualClock};
use ostrel_config::{ConfigDuration, HousekeepingConfig};
use ostrel_gateway_proto::identifiers::{Branch, CallId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, ExchangePattern, Executed, Outcome, OutcomeCode, RejectReason,
};
use ostrel_values::Ts;

use super::*;
use crate::test_support::reported;
use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;

use crate::call_authz::CallAuthz;
use crate::call_log::LogTrace;
use crate::cancellation::Cancellations;
use crate::node_clock::NodeClock;
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::{
    CREATE, CallFixture, CallSettings, LOCAL_START_MICROS, authz_defaults, caller, calling_client,
    cel_compiler, listener, local_clock, op, until_waiting_on,
};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const PAST_THE_DEADLINE: Duration = Duration::from_secs(31);

/// A node whose attachments read the call from the fixture's Backend.
struct Node {
    fixture: CallFixture,
    clock: NodeClock,
    /// The node's own clock, which moves with the Backend's so the node reads the same instant.
    local: Arc<ManualClock>,
    cel: CelCompiler,
    defaults: AuthzDefaultRules,
    /// The Backend time the node's report is made at: the clock stands still until a test moves it, and the
    /// reports are made before any test does.
    reported_at: Ts,
}

impl Node {
    async fn of(fixture: CallFixture) -> Self {
        let local = local_clock();
        let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &fixture.backend)
            .await
            .expect("the fake Backend answers its time");
        fixture.backend.take_calls();
        Self {
            reported_at: fixture.clock.now(),
            fixture,
            clock,
            local,
            cel: cel_compiler(),
            defaults: authz_defaults(),
        }
    }

    async fn running() -> Self {
        Self::of(CallFixture::running(CallSettings::default()).await).await
    }

    /// The node's attachments, with the rules they apply. The compiled rules live as long as the node, so a
    /// test may use them more than once.
    fn attachments(&self) -> Attachments<'_> {
        Attachments::new(
            &self.fixture.backend,
            &self.clock,
            CallAuthz::new(&self.fixture.latest, &self.cel, &self.defaults),
            &housekeeping(),
        )
    }

    fn call_id(&self) -> CallId {
        self.fixture.call_id
    }

    /// Moves Backend time on, and the node's own with it, so the node reads the same instant.
    fn advance(&self, by: Duration) {
        self.fixture
            .clock
            .advance(by)
            .expect("the test clock stays in range");
        self.local
            .advance(by)
            .expect("the test clock stays in range");
    }

    /// Waits for the attachment, moving the clocks by a poll interval each time it waits, until it answers.
    async fn waited_through(&self, attachment: &Attachment) -> Result<Finished, CallRefused> {
        let attachments = self.attachments();
        let mut waiting = std::pin::pin!(attachments.wait(attachment));
        loop {
            tokio::select! {
                biased;
                answered = &mut waiting => return answered,
                () = until_waiting_on(&self.local, "the attachment") => self.advance(POLL_INTERVAL),
            }
        }
    }

    /// How many times the Backend was asked for the record of the call since the last time this was asked.
    fn record_reads_of_the_call(&self) -> usize {
        let call_id = self.call_id();
        self.fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Call { call_id: read } if *read == call_id))
            .count()
    }

    /// How many times the Backend was asked for the status of the call since the last time this was asked.
    fn status_reads_of_the_call(&self) -> usize {
        let call_id = self.call_id();
        self.fixture
            .backend
            .take_calls()
            .iter()
            .filter(
                |call| matches!(call, FakeCall::CallStatus { call_id: read } if *read == call_id),
            )
            .count()
    }
}

/// The node's housekeeping, which gives attachments their poll interval.
fn housekeeping() -> HousekeepingConfig {
    HousekeepingConfig {
        poll_interval: ConfigDuration::from_secs(1),
        ..HousekeepingConfig::default()
    }
}

fn ok(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn the_caller_of_an_admitted_call_waits_until_the_calls_own_deadline() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;

    let (attached, _trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the call takes an attachment");

    assert_eq!(
        attached,
        Attached::Waiting(Attachment::new(node.call_id(), node.fixture.deadline))
    );
}

#[tokio::test]
async fn a_re_attach_that_asks_for_less_time_keeps_its_own_deadline() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;
    node.advance(Duration::from_secs(10));
    let now = node.fixture.clock.now();

    let (attached, _trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            Some(Duration::from_secs(5)),
            None,
            &listener("internal"),
        )
        .await
        .expect("the call takes an attachment");

    assert_eq!(
        attached,
        Attached::Waiting(Attachment::new(
            node.call_id(),
            Ts::try_from(now.unix_micros() + 5_000_000).expect("the deadline stays in range")
        )),
        "a re-attach waits the remaining time it asked for, not the call's"
    );
}

#[tokio::test]
async fn a_re_attach_that_asks_for_more_time_than_the_op_allows_is_tightened() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;
    let now = node.fixture.clock.now();

    let (attached, _trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            Some(Duration::from_secs(300)),
            None,
            &listener("internal"),
        )
        .await
        .expect("the call takes an attachment");

    assert_eq!(
        attached,
        Attached::Waiting(Attachment::new(
            node.call_id(),
            Ts::try_from(now.unix_micros() + 30_000_000).expect("the deadline stays in range")
        )),
        "the op's own timeout bounds every attachment to it"
    );
}

#[tokio::test]
async fn an_attachment_whose_timeout_is_zero_is_refused() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;

    let refused = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            Some(Duration::ZERO),
            None,
            &listener("internal"),
        )
        .await
        .expect_err("no party waits no time at all");

    assert_eq!(
        refused,
        CallRefused::Deadline {
            call_id: node.call_id(),
            error: TtlError::Zero,
        }
    );
}

#[tokio::test]
async fn attaching_to_a_call_no_backend_holds_a_record_of_is_not_found() {
    let node = Node::running().await;
    let gone = CallId::generate();

    let refused = node
        .attachments()
        .attach(&calling_client(), gone, None, None, &listener("internal"))
        .await
        .expect_err("there is nothing to wait on");

    assert_eq!(refused, CallRefused::NotFound { call_id: gone });
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::Call { call_id: gone }],
        "a lookup that finds nothing reads no result"
    );
}

#[tokio::test]
async fn attaching_to_a_finished_call_delivers_its_outcome_and_response() {
    let node = Node::running().await;
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");
    node.fixture.backend.take_calls();

    let (attached, _trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the finished call answers at once");

    assert_eq!(
        attached,
        Attached::Finished(Finished {
            outcome: ok(node.call_id()),
            response: Bytes::from_static(b"the order"),
            branches: Vec::new(),
        })
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: node.call_id()
            },
            FakeCall::Result {
                call_id: node.call_id()
            },
        ]
    );
}

#[tokio::test]
async fn a_client_of_the_scope_of_a_call_reads_the_result_another_client_made_it_produce() {
    let node = Node::running().await;
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");
    let colleague = caller("billing-app", "acme");

    let (attached, _trace) = node
        .attachments()
        .attach(
            &colleague,
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("a client of the same scope may attach");

    assert_eq!(
        attached,
        Attached::Finished(Finished {
            outcome: ok(node.call_id()),
            response: Bytes::from_static(b"the order"),
            branches: Vec::new(),
        })
    );
}

#[tokio::test]
async fn attaching_to_a_finished_call_that_keeps_no_result_reports_result_expired() {
    let node = Node::running().await;
    let completed = Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        call_id: node.call_id().to_string(),
        ..Outcome::default()
    };
    let record = CallRecord {
        state: CallState::Completed,
        outcome: Some(completed.clone()),
        ..node.fixture.record().await
    };
    node.fixture.backend.set_record(node.call_id(), record);

    let refused = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect_err("the result the attachment came for is gone");

    assert_eq!(
        refused,
        CallRefused::ResultExpired {
            call_id: node.call_id(),
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 1,
        }
    );
}

async fn node_of_a_broadcast(decided: Option<DecidedOutcome>) -> Node {
    let node = Node::running().await;
    let mut record = node.fixture.record().await;
    record
        .init
        .policy
        .as_mut()
        .expect("the test record has a policy snapshot")
        .dispatch = Dispatch::Broadcast.into();
    record.branches = ["east", "north"]
        .map(|group| BranchRecord {
            scheduled_retries: Vec::new(),
            branch: Branch::Group(group.parse().expect("a group name")),
            ..record.branches[0].clone()
        })
        .to_vec();
    record.decided_outcome = decided;
    node.fixture.backend.set_record(node.call_id(), record);
    node
}

fn east_decided() -> DecidedOutcome {
    DecidedOutcome {
        outcome: ok(CallId::generate()),
        branches: vec![BranchResult {
            group: "east".to_owned(),
            outcome: Some(ok(CallId::generate())),
            payload: b"east".to_vec(),
        }],
    }
}

#[tokio::test]
async fn a_lookup_of_a_broadcast_in_progress_reports_its_state_with_nothing_decided() {
    let node = node_of_a_broadcast(None).await;

    let found = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await
        .expect("a Broadcast is looked up like a unicast call");

    let CallLookup::InProgress { progress, .. } = found else {
        panic!("the Broadcast has not finished: {found:?}");
    };
    assert_eq!(
        (
            progress.state,
            progress.pending_outcome,
            progress.pending_branches
        ),
        (CallState::Running, None, Vec::new())
    );
}

#[tokio::test]
async fn an_attachment_to_a_broadcast_whose_outcome_is_decided_gets_it_with_the_branches_before_the_call_completes()
 {
    let decided = east_decided();
    let node = node_of_a_broadcast(Some(decided.clone())).await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("a decided Broadcast answers an attachment");

    assert_eq!(
        waiting,
        Waiting::Answered(Finished {
            outcome: decided.outcome,
            response: Bytes::new(),
            branches: decided.branches,
        })
    );
}

#[tokio::test]
async fn a_lookup_reports_the_state_of_a_call_in_progress() {
    let node = Node::running().await;

    let found = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await
        .expect("the call can be waited on");

    assert_eq!(
        found,
        CallLookup::InProgress {
            op: op(CREATE),
            progress: InProgress {
                state: CallState::Running,
                deadline: node.fixture.deadline,
                timeout: Duration::from_secs(30),
                cancel_requested: false,
                progress: None,
                pending_outcome: None,
                pending_branches: Vec::new(),
                attempts: 1,
            }
        }
    );
}

#[tokio::test]
async fn detaching_from_a_call_changes_nothing_about_it() {
    let node = Node::running().await;
    let state = node.fixture.backend.state_of(&node.call_id());
    let attached = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the call takes an attachment");
    node.fixture.backend.take_calls();

    drop(attached);

    assert_eq!(
        node.fixture.backend.take_calls(),
        Vec::new(),
        "an attachment that goes away writes nothing"
    );
    assert_eq!(node.fixture.backend.state_of(&node.call_id()), state);
    assert_eq!(
        node.fixture
            .backend
            .attempt_of(&node.call_id())
            .expect("the call has a claimed attempt")
            .stopping,
        None,
        "a detach is not a cancel"
    );
}

#[tokio::test]
async fn an_attachment_waits_while_its_call_is_still_running() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call can be waited on");

    assert_eq!(
        waiting,
        Waiting::Poll {
            after: POLL_INTERVAL
        }
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::CallStatus {
            call_id: node.call_id()
        }],
        "a call still in progress is one read"
    );
}

#[tokio::test]
async fn a_lost_notification_is_answered_by_the_read_the_idle_poll_at_its_longest_waits_for() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline).after_idle_reads(32);
    let Waiting::Poll { after } = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call can be waited on")
    else {
        panic!("the call is still running");
    };
    assert_eq!(
        after,
        waiting::IDLE_POLL_CAP,
        "the poll of an idle call is stretched to the cap and no further"
    );
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");

    let answered = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call can be waited on");

    let Waiting::Answered(finished) = answered else {
        panic!("the read finds the call finished with no notification: {answered:?}");
    };
    assert_eq!(finished.outcome.code, i32::from(OutcomeCode::Ok));
    assert_eq!(finished.response, Bytes::from_static(b"the order"));
}

#[tokio::test]
async fn an_attachment_whose_own_deadline_passes_leaves_its_call_untouched() {
    let node = Node::running().await;
    let attachment = Attachment::new(
        node.call_id(),
        Ts::try_from(node.fixture.clock.now().unix_micros() + 5_000_000)
            .expect("the deadline stays in range"),
    );
    node.advance(Duration::from_secs(5));

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the attachment ran out of its own time");

    assert_eq!(
        waiting,
        Waiting::Answered(Finished {
            outcome: Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                executed: Executed::Unknown.into(),
                call_id: node.call_id().to_string(),
                attempts: 1,
                ..Outcome::default()
            },
            response: Bytes::new(),
            branches: Vec::new(),
        })
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::CallStatus {
            call_id: node.call_id()
        }],
        "nothing but the read reached the Backend"
    );
    assert_eq!(
        node.fixture.backend.state_of(&node.call_id()),
        Some(CallState::Running),
        "the call runs on for every other party"
    );
    assert_eq!(
        node.fixture.backend.outcome_of(&node.call_id()),
        None,
        "the call has no outcome of its own yet"
    );
    assert_eq!(
        node.fixture
            .backend
            .attempt_of(&node.call_id())
            .expect("the call has a claimed attempt")
            .stopping,
        None,
        "the attempt was never asked to stop"
    );
}

#[tokio::test]
async fn an_attachment_at_the_call_deadline_makes_the_transition_itself() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the attachment ends the call itself");

    assert_eq!(
        waiting,
        Waiting::Answered(Finished {
            outcome: Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                executed: Executed::Unknown.into(),
                attempts: 1,
                call_id: node.call_id().to_string(),
                ..Outcome::default()
            },
            response: Bytes::new(),
            branches: Vec::new(),
        }),
        "the attachment gets the outcome the deadline decided, not one it made up"
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![
            FakeCall::CallStatus {
                call_id: node.call_id()
            },
            FakeCall::Resolve(Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Call(node.call_id()),
                next: Next::Final,
            }),
            FakeCall::CallStatus {
                call_id: node.call_id()
            },
        ],
        "the node makes the transition rather than waiting for a reaper, then reads the outcome"
    );
    assert_eq!(
        node.fixture
            .backend
            .attempt_of(&node.call_id())
            .expect("the call has a claimed attempt")
            .stopping
            .map(|stopping| stopping.reason),
        Some("DEADLINE".to_owned())
    );
}

#[tokio::test]
async fn an_attachment_whose_deadline_transition_is_stale_reads_the_call_again() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::Stale]);

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("another node is handling the deadline");

    assert_eq!(
        waiting,
        Waiting::Poll {
            after: POLL_INTERVAL
        },
        "the node reads the call again every poll interval until an outcome exists"
    );
    assert_eq!(
        node.fixture.backend.state_of(&node.call_id()),
        Some(CallState::Running)
    );
}

#[tokio::test(start_paused = true)]
async fn an_attachment_waits_through_stale_deadlines_until_an_outcome_exists() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::Stale, TransitionReply::Stale]);

    let finished = node
        .waited_through(&attachment)
        .await
        .expect("the deadline finally decides the outcome");

    assert_eq!(
        finished.outcome.code(),
        OutcomeCode::DeadlineExceeded,
        "the attachment keeps retrying until a pending outcome exists"
    );
    assert_eq!(
        node.fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Resolve(_)))
            .count(),
        3,
        "two answers were stale, the third applied"
    );
}

#[tokio::test(start_paused = true)]
async fn an_attachment_waits_for_the_result_of_its_call() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");

    let finished = node
        .attachments()
        .wait(&attachment)
        .await
        .expect("the call answers the attachment");

    assert_eq!(
        finished,
        Finished {
            outcome: ok(node.call_id()),
            response: Bytes::from_static(b"the order"),
            branches: Vec::new(),
        }
    );
}

#[tokio::test]
async fn an_attachment_of_a_cancelled_call_gets_its_outcome_without_waiting_for_the_handler() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    Cancellations::new(
        &node.fixture.backend,
        &*node.fixture.clock,
        CallAuthz::new(&node.fixture.latest, &node.cel, &node.defaults),
    )
    .cancel(
        &calling_client(),
        node.call_id(),
        &CancelReason::try_from("the caller went away").expect("the test reason is short enough"),
    )
    .await
    .expect("the cancel stops the attempt");

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call's outcome is decided");

    assert_eq!(
        waiting,
        Waiting::Answered(Finished {
            outcome: Outcome {
                code: OutcomeCode::Cancelled.into(),
                executed: Executed::Unknown.into(),
                attempts: 1,
                call_id: node.call_id().to_string(),
                ..Outcome::default()
            },
            response: Bytes::new(),
            branches: Vec::new(),
        })
    );
    assert_eq!(
        node.fixture.backend.state_of(&node.call_id()),
        Some(CallState::Running),
        "the handler is still stopping while the party waiting already has the outcome"
    );
}

/// An attachment of a party that joined late, whose own time runs `after` past the call's deadline.
fn outliving_the_call(node: &Node, after: Duration) -> Attachment {
    Attachment::new(
        node.call_id(),
        Ts::try_from(
            node.fixture.deadline.unix_micros() + i64::try_from(after.as_micros()).expect("fits"),
        )
        .expect("the test instant is valid"),
    )
}

async fn pending_of_the_call(node: &Node) -> Outcome {
    node.fixture
        .backend
        .call(&node.call_id())
        .await
        .expect("the fake answers the record")
        .expect("the call has a record")
        .branches
        .into_iter()
        .find_map(|branch| branch.pending_outcome)
        .expect("the call holds a pending outcome")
}

fn answered(outcome: Outcome) -> Waiting {
    Waiting::Answered(Finished {
        outcome,
        response: Bytes::new(),
        branches: Vec::new(),
    })
}

#[tokio::test]
async fn a_party_whose_deadline_is_after_the_calls_waits_through_the_deadline_stop_and_takes_the_late_ok()
 {
    let node = Node::running().await;
    let caller = Attachment::new(node.call_id(), node.fixture.deadline);
    let late = outliving_the_call(&node, Duration::from_secs(50));
    node.advance(PAST_THE_DEADLINE);

    let caller_answer = node
        .attachments()
        .poll(&caller)
        .await
        .expect("the caller is answered");
    let pending_before_the_result = pending_of_the_call(&node).await;
    let late_while_stopping = node
        .attachments()
        .poll(&late)
        .await
        .expect("the call is read");
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the stopping attempt's result completes the call");
    let late_after = node
        .attachments()
        .poll(&late)
        .await
        .expect("the call is read");

    assert_eq!(caller_answer, answered(pending_before_the_result),);
    assert_eq!(
        late_while_stopping,
        Waiting::Poll {
            after: POLL_INTERVAL
        },
        "the stopping attempt may still answer within the party's own time"
    );
    assert_eq!(
        late_after,
        Waiting::Answered(Finished {
            outcome: ok(node.call_id()),
            response: Bytes::from_static(b"the order"),
            branches: Vec::new(),
        })
    );
}

#[tokio::test]
async fn a_party_whose_deadline_is_after_the_calls_takes_the_failure_the_stopping_attempt_ends_with()
 {
    let node = Node::running().await;
    let late = outliving_the_call(&node, Duration::from_secs(50));
    node.advance(PAST_THE_DEADLINE);
    node.attachments()
        .poll(&late)
        .await
        .expect("the deadline transition is made");
    node.fixture
        .backend
        .complete(&node.fixture.attempt, AttemptResult::Cancelled, Next::Final)
        .await
        .expect("the stopping attempt ends without a result");

    let waiting = node
        .attachments()
        .poll(&late)
        .await
        .expect("the call is read");

    let outcome = node
        .fixture
        .backend
        .outcome_of(&node.call_id())
        .expect("the call has its final outcome");
    assert_eq!(outcome.code, i32::from(OutcomeCode::DeadlineExceeded));
    assert_eq!(waiting, answered(outcome));
}

#[tokio::test]
async fn a_party_whose_deadline_is_after_the_calls_gives_up_at_its_own_deadline_while_the_call_stops()
 {
    let node = Node::running().await;
    let late = outliving_the_call(&node, Duration::from_secs(10));
    node.advance(PAST_THE_DEADLINE);
    let before = node
        .attachments()
        .poll(&late)
        .await
        .expect("the call is read");
    node.advance(Duration::from_secs(10));

    let after = node
        .attachments()
        .poll(&late)
        .await
        .expect("the party gives up");

    assert_eq!(
        before,
        Waiting::Poll {
            after: POLL_INTERVAL
        }
    );
    assert_eq!(
        after,
        answered(Outcome {
            attempts: 1,
            ..gave_up(node.call_id(), 1)
        })
    );
}

#[tokio::test]
async fn a_cancel_through_the_node_answers_at_once_a_party_that_waited_on_a_pending_outcome_nobody_cancelled()
 {
    let node = Node::of(
        CallFixture::running_with(CallSettings::default(), |policy| {
            policy.progress_interval_ms = Some(1_000);
        })
        .await,
    )
    .await;
    node.advance(Duration::from_secs(2));
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    let pending = Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        executed: Executed::Unknown.into(),
        attempts: 1,
        call_id: node.call_id().to_string(),
        detail_code: "PROGRESS_TIMEOUT".to_owned(),
        ..Outcome::default()
    };
    let stopped = node
        .fixture
        .backend
        .resolve(Resolve {
            reason: ResolveReason::ProgressMissed,
            target: ResolveTarget::Attempt(node.fixture.attempt.clone()),
            next: Next::Stop {
                pending_outcome: Outcome {
                    code: OutcomeCode::ResponderFailed.into(),
                    detail_code: "PROGRESS_TIMEOUT".to_owned(),
                    ..Outcome::default()
                },
            },
        })
        .await
        .expect("the Backend stops the attempt");
    let waiting_before = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call is in progress");

    Cancellations::new(
        &node.fixture.backend,
        &*node.fixture.clock,
        CallAuthz::new(&node.fixture.latest, &node.cel, &node.defaults),
    )
    .cancel(
        &calling_client(),
        node.call_id(),
        &CancelReason::try_from("the caller went away").expect("the test reason is short enough"),
    )
    .await
    .expect("the cancel is recorded");
    let after = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call's outcome is decided");

    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    assert_eq!(
        waiting_before,
        Waiting::Poll {
            after: POLL_INTERVAL
        },
        "nobody has cancelled, and the party waits for the stopping attempt"
    );
    assert_eq!(after, answered(pending));
    assert_eq!(
        node.fixture.backend.state_of(&node.call_id()),
        Some(CallState::Running),
        "the attempt is still stopping"
    );
}

#[tokio::test]
async fn a_party_that_cancelled_is_answered_the_pending_outcome_of_another_attempts_end_at_once() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    let mut record = node
        .fixture
        .backend
        .call(&node.call_id())
        .await
        .expect("the fake answers the record")
        .expect("the call has a record");
    let pending = Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        executed: Executed::Unknown.into(),
        attempts: 2,
        call_id: node.call_id().to_string(),
        ..Outcome::default()
    };
    for branch in &mut record.branches {
        branch.pending_outcome = Some(pending.clone());
    }
    record.cancel = Some(ostrel_backend::types::CancelMark {
        requested_at: node.fixture.deadline,
        reason: "the caller went away".to_owned(),
        by: "orders-app".to_owned(),
    });
    node.fixture.backend.set_record(node.call_id(), record);

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the call's outcome is decided");

    assert_eq!(waiting, answered(pending));
}

#[tokio::test]
async fn a_backend_the_node_cannot_read_twice_leaves_the_attachment_to_its_next_read() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.fixture.backend.fail(FailingMethod::CallStatus, 2);

    let failed = node.attachments().poll(&attachment).await;

    assert!(
        matches!(
            failed,
            Err(CallRefused::Backend(BackendError::NotExecuted { .. }))
        ),
        "{failed:?}"
    );
}

#[tokio::test]
async fn a_read_of_the_call_that_failed_once_is_made_again_and_answers_the_attachment() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.fixture.backend.fail(FailingMethod::CallStatus, 1);
    node.fixture.backend.take_calls();

    let polled = node.attachments().poll(&attachment).await;

    assert!(polled.is_ok(), "{polled:?}");
    assert_eq!(
        node.fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::CallStatus { .. }))
            .count(),
        2,
        "the call was read twice: the read that failed, and once more"
    );
}

#[tokio::test]
async fn a_read_of_the_result_of_a_finished_call_that_failed_once_is_made_again_and_the_status_answers()
 {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;
    cancelled(&node).await;
    node.fixture.backend.fail(FailingMethod::Result, 1);
    node.fixture.backend.take_calls();

    let looked_up = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await;

    assert!(
        matches!(looked_up, Ok(CallLookup::Finished { .. })),
        "{looked_up:?}"
    );
    assert_eq!(
        node.fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::Result { .. }))
            .count(),
        2,
        "the result was read twice: the read that failed, and once more"
    );
}

#[tokio::test]
async fn a_status_read_whose_read_of_the_call_failed_once_answers() {
    let node = Node::running().await;
    node.fixture.backend.fail(FailingMethod::Call, 1);

    let looked_up = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await;

    assert!(
        matches!(looked_up, Ok(CallLookup::InProgress { .. })),
        "{looked_up:?}"
    );
}

#[tokio::test]
async fn a_status_read_whose_read_of_the_call_failed_twice_is_refused_with_the_failure_and_reads_it_no_third_time()
 {
    let node = Node::running().await;
    node.fixture.backend.fail(FailingMethod::Call, 3);
    node.fixture.backend.take_calls();

    let refused = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await
        .expect_err("the Backend failed twice");

    assert!(
        matches!(
            refused,
            CallRefused::Backend(BackendError::NotExecuted { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(
        node.fixture
            .backend
            .take_calls()
            .into_iter()
            .filter(|call| matches!(call, FakeCall::Call { .. }))
            .count(),
        2
    );
}

#[tokio::test]
async fn the_entries_of_a_call_an_attachment_ended_at_its_deadline_are_gone() {
    let node = Node::of(CallFixture::queued(CallSettings::default()).await).await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);

    node.attachments()
        .poll(&attachment)
        .await
        .expect("the attachment ends the call itself");

    assert_eq!(node.fixture.call_entry(ExpiryKind::CallDeadline), None);
    assert_eq!(node.fixture.attempt_entry(ExpiryKind::Queue), None);
}

#[tokio::test]
async fn an_attachment_whose_deadline_applied_without_an_outcome_reads_the_call_again() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .set_record(node.call_id(), node.fixture.record().await);

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("the deadline applied");

    assert_eq!(
        waiting,
        Waiting::Poll {
            after: POLL_INTERVAL
        },
        "a Backend that took the transition but shows no outcome yet is simply read again"
    );
    assert_eq!(
        node.fixture
            .backend
            .pending_outcome_of(&node.call_id())
            .map(|pending| pending.code()),
        Some(OutcomeCode::DeadlineExceeded),
        "the transition itself applied; only the record this node reads is the one it was given"
    );
}

#[tokio::test]
async fn an_attachment_cannot_be_made_while_backend_time_is_out_of_range() {
    let node = Node::running().await;
    let to_the_last_instant = u64::try_from(i64::MAX - LOCAL_START_MICROS)
        .expect("the test clock starts after the Unix epoch");
    node.local
        .advance(Duration::from_micros(to_the_last_instant))
        .expect("the last instant is one the clock holds");

    let refused = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect_err("a node that cannot read Backend time gives no deadline");

    assert_eq!(
        refused,
        CallRefused::BackendTimeOutOfRange {
            call_id: node.call_id()
        }
    );
}

#[tokio::test]
async fn the_client_that_made_the_call_may_attach_to_it() {
    let node = Node::running().await;

    let (attached, _trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the client that made the call may wait on it");

    assert!(matches!(attached, Attached::Waiting(_)), "{attached:?}");
}

#[tokio::test]
async fn attaching_to_a_call_the_rules_refuse_is_the_answer_an_unknown_call_gets() {
    let node = Node::running().await;
    let unknown = CallId::generate();

    let refused = node
        .attachments()
        .attach(
            &caller("billing-app", ""),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect_err("a party the rules refuse waits on nothing");
    let absent = node
        .attachments()
        .attach(
            &calling_client(),
            unknown,
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect_err("there is nothing to wait on");

    assert_eq!(
        refused,
        CallRefused::NotFound {
            call_id: node.call_id()
        },
        "a refusal is the same refusal a call that does not exist gets"
    );
    assert_eq!(
        refused.outcome(),
        absent.outcome(),
        "the two outcomes are one answer, so no party learns that a call id exists"
    );
    assert_eq!(
        refused.outcome().call_id,
        "",
        "the answer echoes no call id either"
    );
}

#[tokio::test]
async fn looking_up_a_call_the_rules_refuse_is_the_answer_an_unknown_call_gets() {
    let node = Node::running().await;

    let refused = node
        .attachments()
        .look_up(
            &caller("billing-app", ""),
            node.call_id(),
            &listener("internal"),
        )
        .await
        .expect_err("a party the rules refuse sees nothing");

    assert_eq!(
        refused,
        CallRefused::NotFound {
            call_id: node.call_id()
        }
    );
}

#[tokio::test]
async fn an_anonymous_party_may_not_attach_to_a_call() {
    let node = Node::running().await;

    let refused = node
        .attachments()
        .attach(
            &caller("", ""),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect_err("an anonymous party waits on nothing");

    assert_eq!(
        refused,
        CallRefused::NotFound {
            call_id: node.call_id()
        }
    );
}

#[tokio::test]
async fn a_lookup_of_a_finished_call_delivers_the_response_it_kept() {
    let node = Node::running().await;
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");

    let found = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await
        .expect("the client that made the call may see it");

    assert_eq!(
        found,
        CallLookup::Finished {
            op: op(CREATE),
            cancel_requested: false,
            finished: Finished {
                outcome: ok(node.call_id()),
                response: Bytes::from_static(b"the order"),
                branches: Vec::new(),
            }
        }
    );
}

#[tokio::test]
async fn an_attachment_a_party_already_holds_is_read_without_the_rules_again() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.fixture.backend.take_calls();

    let waiting = node
        .attachments()
        .poll(&attachment)
        .await
        .expect("holding the attachment is the proof the rules allowed it");

    assert_eq!(
        waiting,
        Waiting::Poll {
            after: POLL_INTERVAL
        }
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::CallStatus {
            call_id: node.call_id()
        }],
        "a read of a call a party already waits on costs one read and no rule"
    );
}

#[tokio::test(start_paused = true)]
async fn a_watch_of_a_call_wakes_on_the_notification_the_backend_publishes_for_that_call_alone() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;
    node.fixture.backend.notifying();
    let call_id = node.call_id();
    let mut watch = node.attachments().watch(call_id).await;
    node.fixture
        .backend
        .notify(
            ostrel_backend::types::Channel::Call(CallId::generate()),
            ostrel_backend::types::Event::CallChanged {
                call_id: CallId::generate(),
                state: ostrel_backend::types::CallState::Completed,
            },
        )
        .await
        .unwrap_err();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), watch.changed())
            .await
            .is_err(),
        "a notice that names another call wakes nothing"
    );

    node.fixture
        .backend
        .notify(
            ostrel_backend::types::Channel::Call(call_id),
            ostrel_backend::types::Event::CallChanged {
                call_id,
                state: ostrel_backend::types::CallState::Completed,
            },
        )
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(1), watch.changed())
        .await
        .expect("the call changed");
}

const INVALID_ON_INTERNAL: &str = "acme.orders.v1.Orders/Slow";
const UPLOAD: &str = "acme.orders.v1.Orders/Upload";
const UNDECLARED_METHOD: &str = "acme.orders.v1.Orders/Gone";
const UNHELD_PACKAGE: &str = "acme.gone.v1.Gone/Gone";

/// Every way a call of an op can be hidden from a party on a listener, with the listener and the op.
fn hiding_cases() -> [(&'static str, &'static str, &'static str); 2] {
    [
        ("an op the listener does not expose", "public", CREATE),
        (
            "an op exposed only through a label the listener cannot serve",
            "public",
            UPLOAD,
        ),
    ]
}

#[tokio::test]
async fn a_call_of_an_op_the_listener_hides_is_looked_up_as_a_call_that_does_not_exist() {
    for (what, on, op_text) in hiding_cases() {
        let node = Node::running().await;
        let call_id = node.fixture.admit_call_of(op_text).await;
        let unknown = CallId::generate();

        let hidden = node
            .attachments()
            .look_up(&calling_client(), call_id, &listener(on))
            .await;
        let absent = node
            .attachments()
            .look_up(&calling_client(), unknown, &listener(on))
            .await;

        assert_eq!(hidden, Err(CallRefused::NotFound { call_id }), "{what}");
        assert_eq!(
            hidden.map_err(|refused| refused.outcome()),
            absent.map_err(|refused| refused.outcome()),
            "{what}: the answer is the one an unknown call id gets"
        );
        assert_eq!(
            node.fixture.backend.take_calls(),
            vec![
                FakeCall::Call { call_id },
                FakeCall::Call { call_id: unknown }
            ],
            "{what}: the record is read and nothing else"
        );
    }
}

#[tokio::test]
async fn a_call_of_an_op_the_listener_hides_cannot_be_attached_to() {
    for (what, on, op_text) in hiding_cases() {
        let node = Node::running().await;
        let call_id = node.fixture.admit_call_of(op_text).await;
        let unknown = CallId::generate();

        let hidden = node
            .attachments()
            .attach(&calling_client(), call_id, None, None, &listener(on))
            .await;
        let absent = node
            .attachments()
            .attach(&calling_client(), unknown, None, None, &listener(on))
            .await;

        assert_eq!(hidden, Err(CallRefused::NotFound { call_id }), "{what}");
        assert_eq!(
            hidden.map_err(|refused| refused.outcome()),
            absent.map_err(|refused| refused.outcome()),
            "{what}: the answer is the one an unknown call id gets"
        );
        assert_eq!(
            node.fixture.backend.take_calls(),
            vec![
                FakeCall::Call { call_id },
                FakeCall::Call { call_id: unknown }
            ],
            "{what}: the record is read and nothing else"
        );
    }
}

#[tokio::test]
async fn a_call_of_an_op_the_listener_hides_stays_hidden_after_it_has_finished() {
    for (what, on, op_text) in hiding_cases() {
        let node = Node::running().await;
        let call_id = node.fixture.admit_call_of(op_text).await;
        node.fixture.complete_another(call_id, b"a secret").await;
        let unknown = CallId::generate();

        let looked_up = node
            .attachments()
            .look_up(&calling_client(), call_id, &listener(on))
            .await;
        let attached = node
            .attachments()
            .attach(&calling_client(), call_id, None, None, &listener(on))
            .await;
        let absent = node
            .attachments()
            .look_up(&calling_client(), unknown, &listener(on))
            .await;

        assert_eq!(looked_up, Err(CallRefused::NotFound { call_id }), "{what}");
        assert_eq!(attached, Err(CallRefused::NotFound { call_id }), "{what}");
        assert_eq!(
            looked_up.map_err(|refused| refused.outcome()),
            absent.map_err(|refused| refused.outcome()),
            "{what}: the answer is the one an unknown call id gets"
        );
        assert_eq!(
            node.fixture.backend.take_calls(),
            vec![
                FakeCall::Call { call_id },
                FakeCall::Call { call_id },
                FakeCall::Call { call_id: unknown }
            ],
            "{what}: the record is read, the result of the finished call is not"
        );
    }
}

fn stranger() -> Caller {
    caller("billing-app", "")
}

#[tokio::test]
async fn the_answer_to_a_cancel_of_a_running_call_is_its_state_alone_for_a_party_the_attach_rule_refuses()
 {
    let node = Node::running().await;

    let answer = node
        .attachments()
        .look_up_after_cancel(&stranger(), node.call_id(), &listener("internal"))
        .await;

    assert_eq!(
        answer,
        Ok(CancelAnswer::Standing(Standing {
            state: CallState::Running,
            cancel_requested: false,
            ended: None,
        }))
    );
}

#[tokio::test]
async fn the_answer_to_a_cancel_of_a_call_whose_cancel_was_recorded_says_it_is_cancelling() {
    let node = Node::running().await;
    Cancellations::new(
        &node.fixture.backend,
        &*node.fixture.clock,
        CallAuthz::new(&node.fixture.latest, &node.cel, &node.defaults),
    )
    .cancel(
        &calling_client(),
        node.call_id(),
        &CancelReason::try_from("the caller went away").expect("the test reason is short enough"),
    )
    .await
    .expect("the cancel is recorded");

    let answer = node
        .attachments()
        .look_up_after_cancel(&stranger(), node.call_id(), &listener("internal"))
        .await;

    assert!(
        matches!(
            answer,
            Ok(CancelAnswer::Standing(Standing {
                cancel_requested: true,
                ended: None,
                ..
            }))
        ),
        "{answer:?}"
    );
}

#[tokio::test]
async fn the_answer_to_a_cancel_of_a_finished_call_is_how_it_ended_and_nothing_it_answered() {
    let node = Node::running().await;
    let call_id = node.fixture.admit_call_of(CREATE).await;
    node.fixture.complete_another(call_id, b"a secret").await;

    let answer = node
        .attachments()
        .look_up_after_cancel(&stranger(), call_id, &listener("internal"))
        .await;

    assert_eq!(
        answer,
        Ok(CancelAnswer::Standing(Standing {
            state: CallState::Completed,
            cancel_requested: false,
            ended: Some(OutcomeCode::Ok),
        }))
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::Call { call_id }],
        "the record is read and the stored result is not"
    );
}

#[tokio::test]
async fn a_call_that_finishes_after_the_record_was_read_is_answered_as_the_record_said() {
    let node = Node::running().await;
    let call_id = node.fixture.admit_call_of(CREATE).await;
    let gate = node.fixture.backend.hold_next_call_read();
    let attachments = node.attachments();
    let party = stranger();
    let internal = listener("internal");

    let (answer, ()) = tokio::join!(
        attachments.look_up_after_cancel(&party, call_id, &internal),
        async {
            gate.entered().await;
            node.fixture.complete_another(call_id, b"a secret").await;
            gate.release();
        }
    );

    assert_eq!(
        answer,
        Ok(CancelAnswer::Standing(Standing {
            state: CallState::Admitted,
            cancel_requested: false,
            ended: None,
        })),
        "the answer describes the record read, and reads nothing the call kept after it"
    );
}

#[tokio::test]
async fn the_answer_to_a_cancel_is_the_calls_status_for_a_party_the_attach_rule_admits() {
    let node = Node::running().await;
    let call_id = node.fixture.admit_call_of(CREATE).await;
    node.fixture
        .complete_another(call_id, b"the response")
        .await;

    let after_cancel = node
        .attachments()
        .look_up_after_cancel(&calling_client(), call_id, &listener("internal"))
        .await;
    let by_attach_rule = node
        .attachments()
        .look_up(&calling_client(), call_id, &listener("internal"))
        .await;
    let running = node
        .attachments()
        .look_up_after_cancel(&calling_client(), node.call_id(), &listener("internal"))
        .await;

    assert_eq!(after_cancel, by_attach_rule.map(CancelAnswer::Status));
    assert!(
        matches!(
            &after_cancel,
            Ok(CancelAnswer::Status(CallLookup::Finished { finished, .. }))
                if finished.response == Bytes::from_static(b"the response")
        ),
        "{after_cancel:?}"
    );
    assert!(
        matches!(
            running,
            Ok(CancelAnswer::Status(CallLookup::InProgress { .. }))
        ),
        "{running:?}"
    );
}

#[tokio::test]
async fn the_answer_to_a_cancel_of_a_call_the_listener_hides_or_that_does_not_exist_is_not_found() {
    for (what, on, op_text) in hiding_cases() {
        for party in [calling_client(), stranger()] {
            let node = Node::running().await;
            let call_id = node.fixture.admit_call_of(op_text).await;
            let unknown = CallId::generate();

            let hidden = node
                .attachments()
                .look_up_after_cancel(&party, call_id, &listener(on))
                .await;
            let absent = node
                .attachments()
                .look_up_after_cancel(&party, unknown, &listener(on))
                .await;

            assert_eq!(hidden, Err(CallRefused::NotFound { call_id }), "{what}");
            assert_eq!(
                absent,
                Err(CallRefused::NotFound { call_id: unknown }),
                "{what}"
            );
        }
    }
}

#[tokio::test]
async fn the_listener_hides_a_call_before_the_ops_rules_are_asked_who_may_see_it() {
    let node = Node::running().await;
    let call_id = node.fixture.admit_call_of(CREATE).await;
    let stranger = caller("billing-app", "");

    let by_maker = node
        .attachments()
        .look_up(&calling_client(), call_id, &listener("public"))
        .await;
    let by_stranger = node
        .attachments()
        .look_up(&stranger, call_id, &listener("public"))
        .await;

    assert_eq!(
        (by_maker, by_stranger),
        (
            Err(CallRefused::NotFound { call_id }),
            Err(CallRefused::NotFound { call_id })
        ),
        "the Client that made the call, whom the rules allow, is refused as a stranger is"
    );
}

#[tokio::test]
async fn a_call_of_an_invalid_op_the_listener_exposes_is_still_looked_up_and_attached_to() {
    let node = Node::running().await;
    let call_id = node.fixture.admit_call_of(INVALID_ON_INTERNAL).await;

    let found = node
        .attachments()
        .look_up(&calling_client(), call_id, &listener("internal"))
        .await
        .expect("a call whose op can no longer be called is still seen");
    let (attached, _trace) = node
        .attachments()
        .attach(
            &calling_client(),
            call_id,
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("and still waited on");

    assert!(
        matches!(&found, CallLookup::InProgress { op: seen, .. } if *seen == op(INVALID_ON_INTERNAL)),
        "{found:?}"
    );
    assert!(matches!(attached, Attached::Waiting(_)), "{attached:?}");
}

#[tokio::test]
async fn a_call_of_an_op_the_node_no_longer_knows_is_looked_up_and_attached_to_as_a_call_that_does_not_exist()
 {
    for op_text in [UNDECLARED_METHOD, UNHELD_PACKAGE] {
        let node = Node::running().await;
        let call_id = node.fixture.admit_call_of(op_text).await;

        let looked_up = node
            .attachments()
            .look_up(&calling_client(), call_id, &listener("internal"))
            .await;
        let attached = node
            .attachments()
            .attach(
                &calling_client(),
                call_id,
                None,
                None,
                &listener("internal"),
            )
            .await;

        assert_eq!(
            (looked_up, attached),
            (
                Err(CallRefused::NotFound { call_id }),
                Err(CallRefused::NotFound { call_id })
            ),
            "{op_text}"
        );
    }
}

fn half_done() -> ostrel_gateway_proto::ostrel::gateway::v1::Progress {
    ostrel_gateway_proto::ostrel::gateway::v1::Progress {
        percent: Some(50),
        message: "half".to_owned(),
        at: None,
    }
}

impl Node {
    /// The responder of the call's attempt reports `half_done`.
    async fn reports_half_done(&self) {
        self.fixture
            .backend
            .progress(&[ostrel_backend::types::AttemptProgress {
                attempt_ref: self.fixture.attempt.clone(),
                session_id: self.fixture.session.clone(),
                node_id: self.fixture.node_id,
                lease_ttl: Duration::from_secs(60),
                progress: Some(reported(half_done())),
            }])
            .await
            .expect("the responder's heartbeat is accepted");
    }

    fn reported_now(&self) -> Reported {
        Reported {
            report: ostrel_gateway_proto::ostrel::gateway::v1::Progress {
                at: Some(self.reported_at.into()),
                ..half_done()
            },
            read_at: self.clock.backend_now().expect("backend time is in range"),
        }
    }
}

#[tokio::test]
async fn a_wake_whose_deadline_transition_is_stale_carries_no_report_though_the_record_holds_one() {
    let node = Node::running().await;
    node.reports_half_done().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::Stale]);

    let polled = node
        .attachments()
        .poll_reporting(&attachment)
        .await
        .expect("another node is handling the deadline");

    assert_eq!(
        polled,
        (
            Waiting::Poll {
                after: POLL_INTERVAL
            },
            None
        )
    );
}

#[tokio::test]
async fn a_wake_that_made_the_deadline_transition_and_still_waits_carries_the_report_of_the_stopping_attempt()
 {
    let node = Node::running().await;
    node.reports_half_done().await;
    let patient = Attachment::new(
        node.call_id(),
        Ts::try_from(node.fixture.deadline.unix_micros() + 3_600_000_000).expect("an instant"),
    );
    node.advance(PAST_THE_DEADLINE);
    node.fixture.backend.take_calls();

    let polled = node
        .attachments()
        .poll_reporting(&patient)
        .await
        .expect("the deadline transition applies");

    assert_eq!(
        polled,
        (
            Waiting::Poll {
                after: POLL_INTERVAL
            },
            Some(node.reported_now())
        ),
        "a party that waits past the call's deadline waits for the stopping attempt, and is sent its last report"
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![
            FakeCall::CallStatus {
                call_id: node.call_id()
            },
            FakeCall::Resolve(Resolve {
                reason: ResolveReason::Deadline,
                target: ResolveTarget::Call(node.call_id()),
                next: Next::Final,
            }),
            FakeCall::CallStatus {
                call_id: node.call_id()
            },
        ]
    );
}

#[tokio::test]
async fn a_wake_that_made_the_deadline_transition_and_answers_carries_no_report() {
    let node = Node::running().await;
    node.reports_half_done().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    node.advance(PAST_THE_DEADLINE);

    let (waiting, progress) = node
        .attachments()
        .poll_reporting(&attachment)
        .await
        .expect("the deadline transition applies");

    assert!(matches!(waiting, Waiting::Answered(_)), "{waiting:?}");
    assert_eq!(progress, None);
}

#[tokio::test]
async fn a_call_whose_attempt_is_stopping_without_an_answer_for_the_party_carries_its_report() {
    let node = Node::running().await;
    node.reports_half_done().await;
    node.fixture
        .backend
        .resolve(Resolve {
            reason: ResolveReason::ProgressMissed,
            target: ResolveTarget::Attempt(node.fixture.attempt.clone()),
            next: Next::Stop {
                pending_outcome: Outcome {
                    code: OutcomeCode::ResponderFailed.into(),
                    detail_code: "PROGRESS_TIMEOUT".to_owned(),
                    ..Outcome::default()
                },
            },
        })
        .await
        .expect("the Backend stops the attempt");
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);

    let polled = node
        .attachments()
        .poll_reporting(&attachment)
        .await
        .expect("the call is in progress");

    assert_eq!(
        polled,
        (
            Waiting::Poll {
                after: POLL_INTERVAL
            },
            Some(node.reported_now())
        ),
        "the stopping attempt's party waits for its result and is sent the report the record holds"
    );
}

#[tokio::test]
async fn a_call_a_cancel_stopped_answers_the_party_at_once_and_carries_no_report() {
    let node = Node::running().await;
    node.reports_half_done().await;
    node.fixture
        .backend
        .cancel(
            ostrel_backend::types::CallSelector::CallId(node.call_id()),
            ostrel_backend::types::CancelRequest {
                reason: "CALLER".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await
        .expect("the Backend takes the cancel");
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);

    let (waiting, progress) = node
        .attachments()
        .poll_reporting(&attachment)
        .await
        .expect("the call is in progress");

    assert!(matches!(waiting, Waiting::Answered(_)), "{waiting:?}");
    assert_eq!(progress, None, "the answer follows no report");
}

#[tokio::test]
async fn the_report_of_an_attempt_a_retry_replaced_stays_on_the_record_and_is_carried_until_the_new_attempt_reports()
 {
    let node = Node::of(
        CallFixture::running_with(CallSettings::default(), |policy| {
            policy.progress_interval_ms = Some(1_000);
        })
        .await,
    )
    .await;
    node.reports_half_done().await;
    node.advance(Duration::from_secs(2));
    let retry_at =
        Ts::try_from(node.fixture.deadline.unix_micros() - 1_000_000).expect("an instant");
    node.fixture
        .backend
        .resolve(Resolve {
            reason: ResolveReason::ProgressMissed,
            target: ResolveTarget::Attempt(node.fixture.attempt.clone()),
            next: Next::StopAndRetryAt(retry_at),
        })
        .await
        .expect("the Backend schedules the retry");
    assert_eq!(
        node.fixture.backend.state_of(&node.call_id()),
        Some(CallState::Backoff)
    );
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);

    let polled = node
        .attachments()
        .poll_reporting(&attachment)
        .await
        .expect("the call is in progress");

    assert_eq!(
        polled,
        (
            Waiting::Poll {
                after: POLL_INTERVAL
            },
            Some(node.reported_now())
        ),
        "the record keeps the old attempt's report until a new one replaces it"
    );
}

const AMEND: &str = "acme.orders.v1.Orders/Amend";

async fn finished_node() -> Node {
    let node = Node::running().await;
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");
    node.fixture.backend.take_calls();
    node
}

#[tokio::test]
async fn an_attach_expecting_the_op_the_call_is_of_waits_on_it_as_one_expecting_nothing_does() {
    let node = Node::running().await;
    let expected = op(CREATE);

    let expecting = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            Some(&expected),
            &listener("internal"),
        )
        .await
        .map(|(attached, _trace)| attached);
    let expecting_nothing = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .map(|(attached, _trace)| attached);

    assert_eq!(expecting, expecting_nothing);
    assert!(matches!(expecting, Ok(Attached::Waiting(_))));
}

#[tokio::test]
async fn an_attach_expecting_another_op_than_the_calls_is_refused_naming_both_and_reads_only_the_record()
 {
    let node = Node::running().await;
    let expected = op(AMEND);

    let refused = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            Some(&expected),
            &listener("internal"),
        )
        .await;

    assert_eq!(
        refused,
        Err(CallRefused::OtherOp {
            call_id: node.call_id(),
            expected: Box::new(op(AMEND)),
            actual: Box::new(op(CREATE)),
        })
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::Call {
            call_id: node.call_id()
        }],
        "nothing of the call is read beyond its record, and nothing is written"
    );
    let record = node
        .fixture
        .backend
        .call(&node.call_id())
        .await
        .expect("the Backend answers")
        .expect("the call is still there");
    assert_eq!(record.state, CallState::Running);
    assert_eq!(record.cancel, None, "the refusal does not cancel the call");
}

#[tokio::test]
async fn an_attach_expecting_another_op_than_a_finished_calls_is_refused_without_reading_its_result()
 {
    let node = finished_node().await;
    let expected = op(AMEND);

    let refused = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            Some(&expected),
            &listener("internal"),
        )
        .await;

    assert_eq!(
        refused,
        Err(CallRefused::OtherOp {
            call_id: node.call_id(),
            expected: Box::new(op(AMEND)),
            actual: Box::new(op(CREATE)),
        })
    );
    assert_eq!(
        node.fixture.backend.take_calls(),
        vec![FakeCall::Call {
            call_id: node.call_id()
        }],
        "the result of the other op is never read, so none can be sent"
    );
}

#[tokio::test]
async fn an_attach_expecting_the_op_of_a_finished_call_delivers_its_result() {
    let node = finished_node().await;
    let expected = op(CREATE);

    let attached = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            Some(&expected),
            &listener("internal"),
        )
        .await
        .map(|(attached, _trace)| attached);

    assert_eq!(
        attached,
        Ok(Attached::Finished(Finished {
            outcome: ok(node.call_id()),
            response: Bytes::from_static(b"the order"),
            branches: Vec::new(),
        }))
    );
}

#[tokio::test]
async fn a_party_the_attach_rule_refuses_is_told_not_found_and_never_the_op_of_the_call() {
    let node = Node::running().await;
    let expected = op(AMEND);

    let refused = node
        .attachments()
        .attach(
            &caller("stranger", "elsewhere"),
            node.call_id(),
            None,
            Some(&expected),
            &listener("internal"),
        )
        .await;

    assert_eq!(
        refused,
        Err(CallRefused::NotFound {
            call_id: node.call_id()
        })
    );
}

#[tokio::test]
async fn an_attach_on_a_listener_that_hides_the_calls_op_is_not_found_whatever_op_it_expects() {
    for (what, on, op_text) in hiding_cases() {
        let node = Node::running().await;
        let call_id = node.fixture.admit_call_of(op_text).await;
        let expected = op(AMEND);

        let hidden = node
            .attachments()
            .attach(
                &calling_client(),
                call_id,
                None,
                Some(&expected),
                &listener(on),
            )
            .await;

        assert_eq!(hidden, Err(CallRefused::NotFound { call_id }), "{what}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_attachment_that_waits_reads_its_call_again_when_the_clock_reaches_the_poll_interval() {
    let node = Node::running().await;
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    let attachments = node.attachments();
    let scenario = async {
        until_waiting_on(&node.local, "the attachment").await;
        let mut reads = vec![node.status_reads_of_the_call()];
        node.advance(
            POLL_INTERVAL
                .checked_sub(A_MICROSECOND)
                .expect("the interval is longer"),
        );
        reads.push(node.status_reads_of_the_call());
        assert_eq!(
            node.local.sleepers(),
            1,
            "the attachment is still waiting, unwoken"
        );
        node.advance(A_MICROSECOND);
        until_waiting_on(&node.local, "the attachment after its second read").await;
        reads.push(node.status_reads_of_the_call());
        node.fixture
            .backend
            .complete(
                &node.fixture.attempt,
                AttemptResult::Ok {
                    result: Bytes::from_static(b"the order"),
                },
                Next::Final,
            )
            .await
            .expect("the responder's result completes the call");
        node.advance(POLL_INTERVAL);
        reads
    };

    let (finished, reads) = tokio::join!(attachments.wait(&attachment), scenario);

    assert_eq!(
        reads,
        vec![1, 0, 1],
        "one read at the start, none a microsecond short of the poll interval, one at it"
    );
    assert_eq!(
        finished.expect("the call answers the attachment").response,
        Bytes::from_static(b"the order")
    );
}

const A_MICROSECOND: Duration = Duration::from_micros(1);

const STREAMING_PATTERNS: [ExchangePattern; 3] = [
    ExchangePattern::RequestStream,
    ExchangePattern::StreamRequest,
    ExchangePattern::Channel,
];

fn not_attachable_outcome(call_id: CallId) -> Outcome {
    Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        reject_reason: RejectReason::Unsupported.into(),
        detail: "only a call of a request-response op can be attached to".to_owned(),
        detail_code: "PATTERN_UNSUPPORTED".to_owned(),
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_call_of_a_streaming_op_cannot_be_attached_to_whatever_its_pattern() {
    for pattern in STREAMING_PATTERNS {
        let node =
            Node::of(CallFixture::admitted_stream_of(pattern, CallSettings::default()).await).await;

        let refused = node
            .attachments()
            .attach(
                &calling_client(),
                node.call_id(),
                None,
                None,
                &listener("internal"),
            )
            .await
            .expect_err("a stream is followed by the party that made it alone");

        assert_eq!(
            refused,
            CallRefused::NotAttachable {
                call_id: node.call_id()
            },
            "{pattern:?}"
        );
        assert_eq!(
            refused.outcome(),
            not_attachable_outcome(node.call_id()),
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn a_call_of_a_streaming_op_that_has_not_ended_cannot_be_looked_up_whatever_its_pattern() {
    for pattern in STREAMING_PATTERNS {
        let node =
            Node::of(CallFixture::admitted_stream_of(pattern, CallSettings::default()).await).await;

        let refused = node
            .attachments()
            .look_up(&calling_client(), node.call_id(), &listener("internal"))
            .await
            .expect_err("the status of a stream is not read");

        assert_eq!(
            refused,
            CallRefused::NotAttachable {
                call_id: node.call_id()
            },
            "{pattern:?}"
        );
    }
}

/// Ends the call of `node` at once: nobody claimed it, so its cancel completes it.
async fn cancelled(node: &Node) {
    node.fixture
        .backend
        .cancel(
            ostrel_backend::types::CallSelector::CallId(node.call_id()),
            ostrel_backend::types::CancelRequest {
                reason: "the caller gave up".to_owned(),
                by: "orders-app".to_owned(),
            },
        )
        .await
        .expect("the cancel completes a call nobody claimed");
}

#[tokio::test]
async fn the_status_of_a_streaming_call_that_ended_is_read_as_its_outcome_alone_whatever_its_pattern()
 {
    for pattern in STREAMING_PATTERNS {
        let node =
            Node::of(CallFixture::admitted_stream_of(pattern, CallSettings::default()).await).await;
        cancelled(&node).await;

        let looked_up = node
            .attachments()
            .look_up(&calling_client(), node.call_id(), &listener("internal"))
            .await
            .expect("a caller who lost its stream learns how its call ended");

        let CallLookup::Finished {
            finished,
            cancel_requested,
            ..
        } = looked_up
        else {
            panic!("{pattern:?}: the call ended: {looked_up:?}");
        };
        assert_eq!(
            (
                finished.outcome.code(),
                finished.outcome.call_id,
                finished.response,
                finished.branches,
                cancel_requested
            ),
            (
                OutcomeCode::Cancelled,
                node.call_id().to_string(),
                Bytes::new(),
                Vec::new(),
                true
            ),
            "{pattern:?}: the outcome, and no item and no response"
        );
    }
}

#[tokio::test]
async fn the_status_of_a_streaming_call_whose_responder_sent_a_result_with_bytes_tells_no_response()
{
    let node = Node::of(CallFixture::running_stream(CallSettings::default()).await).await;
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"not an item"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");

    let looked_up = node
        .attachments()
        .look_up(&calling_client(), node.call_id(), &listener("internal"))
        .await
        .expect("a caller who lost its stream learns how its call ended");

    let CallLookup::Finished { finished, .. } = looked_up else {
        panic!("the call ended: {looked_up:?}");
    };
    assert_eq!(
        (finished.outcome, finished.response, finished.branches),
        (ok(node.call_id()), Bytes::new(), Vec::new()),
        "the outcome alone: a stream's items are told in its channels and never in its status"
    );
}

#[tokio::test]
async fn a_call_of_a_streaming_op_that_ended_is_still_not_attached_to_whatever_its_pattern() {
    for pattern in STREAMING_PATTERNS {
        let node =
            Node::of(CallFixture::admitted_stream_of(pattern, CallSettings::default()).await).await;
        cancelled(&node).await;

        let refused = node
            .attachments()
            .attach(
                &calling_client(),
                node.call_id(),
                None,
                None,
                &listener("internal"),
            )
            .await
            .expect_err(
                "an attach follows a call to its end and a stream is followed by its party alone",
            );

        assert_eq!(
            refused,
            CallRefused::NotAttachable {
                call_id: node.call_id()
            },
            "{pattern:?}"
        );
    }
}

#[tokio::test]
async fn a_party_the_attach_rule_refuses_is_not_told_that_a_call_streams() {
    let node = Node::of(
        CallFixture::admitted_stream_of(ExchangePattern::RequestStream, CallSettings::default())
            .await,
    )
    .await;

    let refused = node
        .attachments()
        .attach(
            &caller("billing-app", ""),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect_err("a party the rules refuse waits on nothing");

    assert_eq!(
        refused,
        CallRefused::NotFound {
            call_id: node.call_id()
        }
    );
}

#[tokio::test]
async fn the_answer_to_a_cancel_of_a_streaming_call_is_still_given() {
    let node = Node::of(
        CallFixture::admitted_stream_of(ExchangePattern::RequestStream, CallSettings::default())
            .await,
    )
    .await;

    let answer = node
        .attachments()
        .look_up_after_cancel(&calling_client(), node.call_id(), &listener("internal"))
        .await
        .expect("a stream is cancelled by the party that made it, and told how it stands");

    assert!(matches!(answer, CancelAnswer::Status(_)), "{answer:?}");
}

/// What a re-attach by call id handed the sink of a node that describes its spans.
async fn attaching_described(
    node: &Node,
    party: &Caller,
    call_id: CallId,
) -> Vec<crate::spans::FinishedSpan> {
    use crate::span_id_draw::SpanIdDraw;
    use crate::spans::{AdmitSpans, RecordingSpans, SampleRatio, SpanDetail};

    let spans = RecordingSpans::default();
    let draw = |_bound: std::num::NonZeroU64| 6_u64;
    let attachments = node.attachments().describing_attaches_by(
        AdmitSpans::new(
            Arc::new(spans.clone()),
            SpanDetail::default(),
            SampleRatio::try_from(1.0).expect("a ratio"),
        ),
        SpanIdDraw { below: &draw },
    );
    let _attached = attachments
        .attach(party, call_id, None, None, &listener("internal"))
        .await;
    spans.taken()
}

#[tokio::test]
async fn a_re_attach_has_an_admit_span_of_its_own_linked_to_the_call_span_of_the_call_it_joined() {
    for finished in [false, true] {
        let node = Node::running().await;
        if finished {
            node.fixture
                .backend
                .complete(
                    &node.fixture.attempt,
                    AttemptResult::Ok {
                        result: Bytes::from_static(b"the order"),
                    },
                    Next::Final,
                )
                .await
                .expect("the responder's result completes the call");
        }
        let record = node.fixture.record().await;

        let described = attaching_described(&node, &calling_client(), node.call_id()).await;

        assert_eq!(described.len(), 1, "finished: {finished}");
        let span = &described[0];
        assert_eq!(span.name, format!("ostrel.admit {CREATE}"));
        assert_eq!(span.kind, crate::spans::SpanKind::Server);
        assert_eq!(
            span.parent_span_id, None,
            "a re-attach sends no context: a root"
        );
        assert_ne!(span.span_id, record.span_id);
        assert_ne!(
            span.trace_id.to_string(),
            crate::test_support::CALL_TRACE_ID
        );
        assert_eq!(
            span.links,
            vec![crate::spans::SpanLink {
                trace_id: crate::trace_context::TraceId::from_traceparent(&format!(
                    "00-{}-00f067aa0ba902b7-01",
                    crate::test_support::CALL_TRACE_ID
                ))
                .unwrap(),
                span_id: record.span_id,
            }]
        );
        assert!(
            span.attributes
                .contains(&crate::spans::SpanAttribute::CallId(node.call_id()))
        );
        assert!(
            span.attributes
                .contains(&crate::spans::SpanAttribute::ClientId(
                    crate::spans::ClientName::new(crate::test_support::CALLING_CLIENT)
                ))
        );
    }
}

#[tokio::test]
async fn a_re_attach_that_is_refused_or_finds_no_call_describes_no_span() {
    let node = Node::running().await;
    let stranger = caller("someone-else", "other");

    assert_eq!(
        attaching_described(&node, &stranger, node.call_id()).await,
        Vec::new(),
        "a party the rule refuses"
    );
    assert_eq!(
        attaching_described(&node, &calling_client(), CallId::generate()).await,
        Vec::new(),
        "a call nobody holds"
    );
}

fn the_calls_log_trace() -> LogTrace {
    LogTrace {
        trace_id: crate::trace_context::TraceId::from_traceparent(&format!(
            "00-{}-00f067aa0ba902b7-01",
            crate::test_support::CALL_TRACE_ID
        ))
        .expect("a trace id"),
        call_span: ostrel_backend::types::SpanId::try_from([1; 8]).expect("a span id"),
    }
}

#[tokio::test]
async fn a_re_attach_to_a_call_in_progress_answers_the_trace_and_span_of_the_call_it_read() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;

    let (attached, trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the call takes an attachment");

    assert!(matches!(attached, Attached::Waiting(_)), "{attached:?}");
    assert_eq!(trace, Some(the_calls_log_trace()));
    assert_eq!(
        node.record_reads_of_the_call(),
        1,
        "the trace costs no read"
    );
}

#[tokio::test]
async fn a_re_attach_to_a_finished_call_answers_the_trace_and_span_of_the_call_it_read() {
    let node = Node::running().await;
    node.fixture
        .backend
        .complete(
            &node.fixture.attempt,
            AttemptResult::Ok {
                result: Bytes::from_static(b"the order"),
            },
            Next::Final,
        )
        .await
        .expect("the responder's result completes the call");

    let (attached, trace) = node
        .attachments()
        .attach(
            &calling_client(),
            node.call_id(),
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the finished call is attached");

    assert!(matches!(attached, Attached::Finished(_)), "{attached:?}");
    assert_eq!(trace, Some(the_calls_log_trace()));
}

#[tokio::test]
async fn a_re_attach_to_a_call_whose_record_keeps_no_trace_answers_none() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;
    let mut untraced = node
        .fixture
        .backend
        .admitted_call(&node.call_id())
        .expect("the fixture's call was admitted");
    untraced.call_id = CallId::generate();
    untraced.record.call_id = untraced.call_id.to_string();
    untraced.record.trace = None;
    node.fixture
        .backend
        .admit(untraced.clone())
        .await
        .expect("the copy is admitted");
    node.fixture.backend.take_calls();

    let (_attached, trace) = node
        .attachments()
        .attach(
            &calling_client(),
            untraced.call_id,
            None,
            None,
            &listener("internal"),
        )
        .await
        .expect("the call takes an attachment");

    assert_eq!(trace, None);
}

mod opened_results {
    use ostrel_backend::types::AppErrorBlob;
    use ostrel_crypto::Purpose;
    use ostrel_gateway_proto::ostrel::gateway::v1::AppError;
    use prost::Message as _;

    use super::*;
    use crate::payload_seal::Place;
    use crate::test_seal::{SealRig, seal_rig};

    const RESPONSE: &[u8] = b"the response marker";
    const ERROR_PAYLOAD: &[u8] = b"the error payload marker";
    const OUT_OF_STOCK: &str = "acme.orders.v1.OutOfStock";

    async fn encrypting_node() -> Node {
        Node::of(
            CallFixture::running_with(CallSettings::default(), |policy| {
                policy.encrypt_payloads = true;
            })
            .await,
        )
        .await
    }

    async fn sealed(rig: &SealRig, call_id: CallId, purpose: Purpose, plain: &[u8]) -> Bytes {
        let call_id = call_id.to_string();
        rig.seal
            .seal(
                true,
                &Place {
                    call_id: &call_id,
                    op_id: CREATE,
                    tenant: "",
                    purpose,
                    seq: 0,
                },
                Bytes::copy_from_slice(plain),
            )
            .await
            .expect("the field seals")
    }

    async fn complete_with(node: &Node, result: AttemptResult) {
        node.fixture
            .backend
            .complete(&node.fixture.attempt, result, Next::Final)
            .await
            .expect("the responder's result completes the call");
        node.fixture.backend.take_calls();
    }

    async fn declared_error(rig: &SealRig, call_id: CallId, payload: &[u8]) -> AttemptResult {
        AttemptResult::AppError {
            err: AppErrorBlob(Bytes::from(
                AppError {
                    r#type: OUT_OF_STOCK.to_owned(),
                    payload: sealed(rig, call_id, Purpose::AppError, payload)
                        .await
                        .to_vec(),
                    retryable: false,
                    message: "no stock left".to_owned(),
                }
                .encode_to_vec(),
            )),
            retryable: false,
        }
    }

    async fn attached(node: &Node, rig: &SealRig) -> Finished {
        let (attached, _trace) = node
            .attachments()
            .opening_by(Arc::clone(&rig.seal))
            .attach(
                &calling_client(),
                node.call_id(),
                None,
                None,
                &listener("internal"),
            )
            .await
            .expect("the finished call answers at once");
        let Attached::Finished(finished) = attached else {
            panic!("the call had finished: {attached:?}");
        };
        finished
    }

    fn internal(node: &Node, detail: &str, detail_code: &str) -> Outcome {
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::Yes.into(),
            detail: detail.to_owned(),
            detail_code: detail_code.to_owned(),
            attempts: 1,
            call_id: node.call_id().to_string(),
            ..Outcome::default()
        }
    }

    #[tokio::test]
    async fn the_response_of_a_finished_call_is_delivered_opened() {
        let rig = seal_rig();
        let node = encrypting_node().await;
        let result = sealed(&rig, node.call_id(), Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let finished = attached(&node, &rig).await;

        assert_eq!(
            finished,
            Finished {
                outcome: ok(node.call_id()),
                response: Bytes::from_static(RESPONSE),
                branches: Vec::new(),
            }
        );
    }

    #[tokio::test]
    async fn the_declared_error_payload_of_a_finished_call_is_delivered_opened() {
        let rig = seal_rig();
        let node = encrypting_node().await;
        let result = declared_error(&rig, node.call_id(), ERROR_PAYLOAD).await;
        complete_with(&node, result).await;

        let finished = attached(&node, &rig).await;

        assert_eq!(
            finished.outcome.app_error,
            Some(AppError {
                r#type: OUT_OF_STOCK.to_owned(),
                payload: ERROR_PAYLOAD.to_vec(),
                retryable: false,
                message: "no stock left".to_owned(),
            })
        );
        assert_eq!(finished.outcome.code, i32::from(OutcomeCode::AppError));
    }

    #[tokio::test]
    async fn a_second_party_is_served_the_same_cached_answer_opened_for_the_call_that_produced_it()
    {
        let rig = seal_rig();
        let node = encrypting_node().await;
        let result = sealed(&rig, node.call_id(), Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let first = attached(&node, &rig).await;
        let duplicate = attached(&node, &rig).await;

        assert_eq!(first.response, Bytes::from_static(RESPONSE));
        assert_eq!(duplicate, first);
    }

    #[tokio::test]
    async fn the_status_of_a_streaming_call_is_read_without_opening_a_response_that_cannot_be_opened()
     {
        let rig = seal_rig();
        let node = Node::of(
            CallFixture::running_stream_with(CallSettings::default(), |policy| {
                policy.encrypt_payloads = true;
            })
            .await,
        )
        .await;
        let rebound_from = CallId::generate();
        let result = sealed(&rig, rebound_from, Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let looked_up = node
            .attachments()
            .opening_by(Arc::clone(&rig.seal))
            .look_up(&calling_client(), node.call_id(), &listener("internal"))
            .await
            .expect("a caller who lost its stream learns how its call ended");

        let CallLookup::Finished { finished, .. } = looked_up else {
            panic!("the call ended: {looked_up:?}");
        };
        assert_eq!(
            (finished.outcome, finished.response),
            (ok(node.call_id()), Bytes::new()),
            "a response that is never told is never opened, whatever its bytes"
        );
    }

    #[tokio::test]
    async fn an_answer_sealed_for_another_call_is_never_delivered() {
        let rig = seal_rig();
        let node = encrypting_node().await;
        let rebound_from = CallId::generate();
        let result = sealed(&rig, rebound_from, Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let finished = attached(&node, &rig).await;

        assert_eq!(
            finished,
            Finished {
                outcome: internal(
                    &node,
                    "a payload of the call is not a valid envelope",
                    "PAYLOAD_CORRUPT"
                ),
                response: Bytes::new(),
                branches: Vec::new(),
            }
        );
    }

    #[tokio::test]
    async fn an_answer_sealed_for_another_purpose_is_never_delivered() {
        let rig = seal_rig();
        let node = encrypting_node().await;
        let result = sealed(&rig, node.call_id(), Purpose::Request, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let finished = attached(&node, &rig).await;

        assert_eq!(finished.outcome.detail_code, "PAYLOAD_CORRUPT");
        assert_eq!(finished.response, Bytes::new());
    }

    #[tokio::test]
    async fn a_response_in_the_clear_where_an_envelope_is_due_is_never_delivered() {
        let rig = seal_rig();
        let node = encrypting_node().await;
        complete_with(
            &node,
            AttemptResult::Ok {
                result: Bytes::from_static(RESPONSE),
            },
        )
        .await;

        let finished = attached(&node, &rig).await;

        assert_eq!(finished.outcome.detail_code, "PAYLOAD_CORRUPT");
        assert_eq!(finished.response, Bytes::new());
    }

    #[tokio::test]
    async fn an_error_payload_sealed_for_another_call_is_never_delivered() {
        let rig = seal_rig();
        let node = encrypting_node().await;
        let result = declared_error(&rig, CallId::generate(), ERROR_PAYLOAD).await;
        complete_with(&node, result).await;

        let finished = attached(&node, &rig).await;

        assert_eq!(finished.outcome.code, i32::from(OutcomeCode::Internal));
        assert_eq!(finished.outcome.detail_code, "PAYLOAD_CORRUPT");
        assert_eq!(finished.outcome.app_error, None);
    }

    #[tokio::test]
    async fn an_answer_whose_key_this_node_cannot_get_is_a_key_unavailable_answer() {
        let sealing_node = seal_rig();
        let reading_node = seal_rig();
        let node = encrypting_node().await;
        let result = sealed(&sealing_node, node.call_id(), Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let finished = attached(&node, &reading_node).await;

        assert_eq!(
            finished,
            Finished {
                outcome: internal(
                    &node,
                    "the key for the call's payloads is unavailable",
                    "KEY_UNAVAILABLE"
                ),
                response: Bytes::new(),
                branches: Vec::new(),
            }
        );
    }

    /// A node whose clock waits on the runtime's paused time, so that a wait for a key is run through.
    async fn waiting_node() -> Node {
        let fixture = CallFixture::running_with(CallSettings::default(), |policy| {
            policy.encrypt_payloads = true;
        })
        .await;
        let clock = NodeClock::sync(
            crate::test_support::auto_local_clock() as Arc<dyn Clock>,
            &fixture.backend,
        )
        .await
        .expect("the fake Backend answers its time");
        fixture.backend.take_calls();
        Node {
            reported_at: fixture.clock.now(),
            fixture,
            clock,
            local: local_clock(),
            cel: cel_compiler(),
            defaults: authz_defaults(),
        }
    }

    fn unavailable() -> ostrel_crypto::ProviderError {
        ostrel_crypto::ProviderError::Unavailable {
            reason: "no route".to_owned(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_response_of_a_finished_call_whose_key_comes_late_is_delivered_opened() {
        let sealing = seal_rig();
        let reading = crate::test_seal::reading_rig(&sealing);
        reading
            .provider
            .fail_next_unwraps([unavailable(), unavailable()]);
        let node = waiting_node().await;
        let result = sealed(&sealing, node.call_id(), Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let finished = attached(&node, &reading).await;

        assert_eq!(
            finished,
            Finished {
                outcome: ok(node.call_id()),
                response: Bytes::from_static(RESPONSE),
                branches: Vec::new(),
            }
        );
        assert_eq!(reading.provider.unwrapped(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn the_declared_error_of_a_finished_call_whose_key_comes_late_is_delivered_opened() {
        let sealing = seal_rig();
        let reading = crate::test_seal::reading_rig(&sealing);
        reading.provider.fail_next_unwraps([unavailable()]);
        let node = waiting_node().await;
        let result = declared_error(&sealing, node.call_id(), ERROR_PAYLOAD).await;
        complete_with(&node, result).await;

        let finished = attached(&node, &reading).await;

        assert_eq!(finished.outcome.code, i32::from(OutcomeCode::AppError));
        assert_eq!(
            finished.outcome.app_error.map(|error| error.payload),
            Some(ERROR_PAYLOAD.to_vec())
        );
        assert_eq!(reading.provider.unwrapped(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_result_whose_key_the_provider_refuses_is_told_key_unavailable_after_one_try() {
        let sealing = seal_rig();
        let reading = crate::test_seal::reading_rig(&sealing);
        reading
            .provider
            .fail_next_unwraps([ostrel_crypto::ProviderError::Refused {
                reason: "key disabled".to_owned(),
            }]);
        let node = waiting_node().await;
        let result = sealed(&sealing, node.call_id(), Purpose::Result, RESPONSE).await;
        complete_with(&node, AttemptResult::Ok { result }).await;

        let finished = attached(&node, &reading).await;

        assert_eq!(finished.outcome.detail_code, "KEY_UNAVAILABLE");
        assert_eq!(finished.response, Bytes::new());
        assert_eq!(reading.provider.unwrapped(), 1);
    }

    #[tokio::test]
    async fn a_call_that_does_not_encrypt_is_delivered_as_stored_whatever_the_seal() {
        let rig = seal_rig();
        let node = Node::running().await;
        complete_with(
            &node,
            AttemptResult::Ok {
                result: Bytes::from_static(RESPONSE),
            },
        )
        .await;

        let finished = attached(&node, &rig).await;

        assert_eq!(finished.response, Bytes::from_static(RESPONSE));
        assert_eq!(finished.outcome, ok(node.call_id()));
    }
}

#[tokio::test(start_paused = true)]
async fn a_node_that_completes_a_call_wakes_its_own_watch_though_the_backend_notifies_nothing() {
    let node = Node::of(CallFixture::admitted(CallSettings::default()).await).await;
    let call_id = node.call_id();
    let wakes = LocalCallWakes::new();
    let mut watch = node
        .attachments()
        .waking_locally(Arc::clone(&wakes))
        .watch(call_id)
        .await;
    assert!(
        tokio::time::timeout(Duration::from_secs(1), watch.changed())
            .await
            .is_err(),
        "nothing completed yet"
    );

    wakes.completed(call_id);

    tokio::time::timeout(Duration::from_secs(1), watch.changed())
        .await
        .expect("the node woke its own watch at once");
}
