use std::sync::{Arc, Barrier};
use std::time::Duration;

use ostrel_auth::authz::AuthzDefaultRules;
use ostrel_auth::cel::CelCompiler;
use ostrel_backend::Clock;
use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::types::{
    CallSelector, CallState, CancelRequest, ClaimId, Expired, ExpiryId, ExpirySubject, NodeInfo,
};
use ostrel_config::HousekeepingConfig;
use ostrel_gateway_proto::identifiers::{Branch, CallId};
use ostrel_gateway_proto::ostrel::RetryOn;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::{NodeId, Ts};

use super::*;
use crate::attachments::{Attachment, Attachments, Finished};
use crate::call_authz::CallAuthz;
use crate::dispatch::GroupDraw;
use crate::metrics::{BuildInfo, Metrics};
use crate::node_clock::NodeClock;
use crate::node_lease::{LEASE_TTL, NodeLease};
use crate::subscriptions::Subscriptions;
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply, unclaimed};
use crate::test_support::{
    A_QUARTER_SECOND, CallFixture, CallSettings, SteppedClock, a_quarter_second_after, asking_node,
    at_least_once, authz_defaults, cel_compiler, config, jittered_fully, local_clock, logging,
    new_call, retrying, until_waiting_on,
};

/// The dispatch grace of the fixture's call, after which its watchdog is due.
const DISPATCH_GRACE: Duration = Duration::from_secs(5);
/// The claim grace a dispatch gives a queued invocation, after which its queue expiry is due.
const CLAIM_GRACE: Duration = Duration::from_secs(5);
/// The timeout of the calls the fixtures admit by default.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Past the 30 s deadline of the fixture's call.
const PAST_THE_DEADLINE: Duration = Duration::from_secs(31);
/// Past the 30 s lease the fixture's responder claimed its attempt with.
const PAST_THE_LEASE: Duration = Duration::from_secs(31);
/// The stop grace of a call the fixtures bound.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// A call whose timeout outlives the lease of the attempt the fixture's responder claimed.
const OUTLIVES_THE_LEASE: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

fn housekeeping() -> HousekeepingConfig {
    config().housekeeping
}

/// A draw that always answers the first candidate group.
fn first_group() -> GroupDraw<'static> {
    GroupDraw { below: &|_bound| 0 }
}

/// A jitter that always answers the shortest wait, a fifth less than the interval.
fn shortest() -> IntervalJitter<'static> {
    IntervalJitter { below: &|_bound| 0 }
}

/// A jitter that always answers the longest wait, a fifth more than the interval.
fn longest() -> IntervalJitter<'static> {
    IntervalJitter {
        below: &|bound| bound.get() - 1,
    }
}

/// A node reaping the entries of the Backend its call lives in.
struct Node {
    fixture: CallFixture,
    clock: NodeClock,
    /// The node's own clock, which moves with the Backend's so the node reads the same instant.
    local: Arc<SteppedClock>,
    cel: CelCompiler,
    defaults: AuthzDefaultRules,
}

impl Node {
    async fn of(fixture: CallFixture) -> Self {
        let local = SteppedClock::new();
        let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &fixture.backend)
            .await
            .expect("the fake Backend answers its time");
        fixture.backend.take_calls();
        Self {
            fixture,
            clock,
            local,
            cel: cel_compiler(),
            defaults: authz_defaults(),
        }
    }

    async fn admitted(settings: CallSettings) -> Self {
        Self::of(CallFixture::admitted(settings).await).await
    }

    async fn running(settings: CallSettings) -> Self {
        Self::of(CallFixture::running(settings).await).await
    }

    /// A node whose watchdog enqueued the call's invocation, so its queue expiry is a claim grace from then
    /// and comes before the call's own deadline.
    async fn queued() -> Self {
        let node = Self::admitted(CallSettings::default()).await;
        node.advance(DISPATCH_GRACE);
        let dispatched = node
            .reapers()
            .pass(ExpiryKind::Dispatch)
            .await
            .expect("the watchdog dispatches the call");
        assert_eq!(dispatched.claimed, 1);
        node.fixture.backend.take_calls();
        node
    }

    fn reapers(&self) -> Reapers<'_> {
        self.reaping(&housekeeping(), shortest())
    }

    /// Reapers of a node whose backoff draw always answers a quarter of a second.
    fn reapers_backing_off_a_quarter_second(&self) -> Reapers<'_> {
        Reapers::new(
            &self.fixture.backend,
            Dispatcher::new(
                &self.fixture.backend,
                &self.clock,
                asking_node(),
                &housekeeping(),
                first_group(),
            )
            .backing_off_by(A_QUARTER_SECOND),
            &housekeeping(),
            shortest(),
        )
    }

    fn reaping<'a>(
        &'a self,
        housekeeping: &HousekeepingConfig,
        jitter: IntervalJitter<'a>,
    ) -> Reapers<'a> {
        Reapers::new(
            &self.fixture.backend,
            Dispatcher::new(
                &self.fixture.backend,
                &self.clock,
                asking_node(),
                housekeeping,
                first_group(),
            ),
            housekeeping,
            jitter,
        )
    }

    fn call_id(&self) -> CallId {
        self.fixture.call_id
    }

    fn outcome(&self) -> Option<Outcome> {
        self.fixture.backend.outcome_of(&self.call_id())
    }

    fn state(&self) -> Option<CallState> {
        self.fixture.backend.state_of(&self.call_id())
    }

    /// Moves Backend time on, and the node's own with it, so the node reads the same instant.
    fn advance(&self, by: Duration) {
        self.fixture
            .clock
            .advance(by)
            .expect("the test clock stays in range");
        self.local.pass(by);
    }

    /// Cancels the call in the Backend, which stops its attempt with `CANCELLED` pending.
    async fn cancel(&self) {
        self.fixture
            .backend
            .cancel(
                CallSelector::CallId(self.call_id()),
                CancelRequest {
                    reason: "the caller went away".to_owned(),
                    by: "orders-app".to_owned(),
                },
            )
            .await
            .expect("the fake Backend takes the cancel");
        self.fixture.backend.take_calls();
    }

    /// The entry of `kind` about the call, as a reaper claims it.
    async fn claim(&self, kind: ExpiryKind) -> Vec<Expired> {
        self.fixture
            .backend
            .claim_expired(
                ClaimId::generate(),
                kind,
                housekeeping().reaper_batch,
                CLAIM_TTL,
            )
            .await
            .expect("the fake Backend answers the claim")
    }

    /// How many claims of due entries the Backend received.
    fn claims(&self) -> usize {
        self.fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::ClaimExpired { .. }))
            .count()
    }
}

fn outcome_of(code: OutcomeCode, executed: Executed, attempts: u32, call_id: CallId) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        attempts,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

#[test]
fn the_core_loop_runs_one_reaper_for_every_expiry_kind_its_calls_create() {
    assert_eq!(
        Reapers::KINDS,
        [
            ExpiryKind::NodeLease,
            ExpiryKind::Dispatch,
            ExpiryKind::Wait,
            ExpiryKind::AttemptLease,
            ExpiryKind::AttemptTimeout,
            ExpiryKind::Progress,
            ExpiryKind::StopGrace,
            ExpiryKind::Queue,
            ExpiryKind::CallDeadline,
            ExpiryKind::RetryDue,
            ExpiryKind::StreamIdle,
        ]
    );
    assert_eq!(
        ExpiryKind::ALL
            .into_iter()
            .filter(|kind| !Reapers::KINDS.contains(kind))
            .collect::<Vec<_>>(),
        Vec::<ExpiryKind>::new(),
        "every kind of expiry entry has a reaper"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pass_leaves_the_entries_it_has_no_time_left_to_handle_to_be_claimed_again() {
    let node = Node::admitted(OUTLIVES_THE_LEASE).await;
    let other = new_call(
        OUTLIVES_THE_LEASE,
        Ts::try_from(node.fixture.backend.now_micros()).expect("the test instant is valid"),
    );
    let other_id = other.call_id;
    node.fixture
        .backend
        .admit(other)
        .await
        .expect("the second call is admitted");
    node.advance(DISPATCH_GRACE);
    let gate = node.fixture.backend.hold_next_call_read();

    let reapers = node.reapers();
    let (pass, ()) = tokio::join!(
        async {
            reapers
                .pass(ExpiryKind::Dispatch)
                .await
                .expect("the reaper claims the due watchdogs")
        },
        async {
            gate.entered().await;
            node.local.pass_monotonic_only(HANDLING_WINDOW);
            gate.release();
        }
    );

    assert_eq!(
        pass,
        ReaperPass {
            kind: ExpiryKind::Dispatch,
            claimed: 2,
            deferred: 1,
            failed: 0,
        }
    );
    let states = [node.fixture.call_id, other_id].map(|id| node.fixture.backend.state_of(&id));
    assert_eq!(
        states
            .iter()
            .filter(|state| **state == Some(CallState::Admitted))
            .count(),
        1,
        "the entry handled is dispatched or ended, the one left is untouched"
    );
    let left = [node.fixture.call_id, other_id]
        .into_iter()
        .find(|id| node.fixture.backend.state_of(id) == Some(CallState::Admitted))
        .expect("one call is left admitted");
    assert!(
        node.fixture
            .backend
            .expiry_entry(ExpiryKind::Dispatch, &ExpirySubject::Call(left))
            .is_some(),
        "the entry left is neither acknowledged nor lost"
    );

    node.advance(CLAIM_TTL);
    let again = node
        .reapers()
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the entry left comes due again");
    assert_eq!(again.claimed, 1);
    assert_eq!(again.deferred, 0);
    assert_ne!(
        node.fixture.backend.state_of(&left),
        Some(CallState::Admitted)
    );
}

/// The pass over two due watchdogs, with `between` run while the first is being handled.
async fn a_pass_over_two_due_entries(between: impl AsyncFnOnce(&Node)) -> ReaperPass {
    let node = Node::admitted(OUTLIVES_THE_LEASE).await;
    let other = new_call(
        OUTLIVES_THE_LEASE,
        Ts::try_from(node.fixture.backend.now_micros()).expect("the test instant is valid"),
    );
    node.fixture
        .backend
        .admit(other)
        .await
        .expect("the second call is admitted");
    node.advance(DISPATCH_GRACE);
    let gate = node.fixture.backend.hold_next_call_read();
    let reapers = node.reapers();
    let (pass, ()) = tokio::join!(
        async {
            reapers
                .pass(ExpiryKind::Dispatch)
                .await
                .expect("the reaper claims the due watchdogs")
        },
        async {
            gate.entered().await;
            between(&node).await;
            gate.release();
        }
    );
    pass
}

#[tokio::test(start_paused = true)]
async fn a_pass_defers_the_entries_once_the_nodes_monotonic_reading_has_moved_the_handling_window_though_the_runtime_stood_still()
 {
    let pass = a_pass_over_two_due_entries(async |node| {
        node.local.pass_monotonic_only(HANDLING_WINDOW);
    })
    .await;

    assert_eq!(
        pass,
        ReaperPass {
            kind: ExpiryKind::Dispatch,
            claimed: 2,
            deferred: 1,
            failed: 0,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_pass_handles_every_entry_while_the_nodes_monotonic_reading_is_a_microsecond_short_of_the_handling_window_whatever_the_runtime_and_the_wall_say()
 {
    let pass = a_pass_over_two_due_entries(async |node| {
        node.local.pass_monotonic_only(
            HANDLING_WINDOW
                .checked_sub(A_MICROSECOND)
                .expect("the window is longer than a microsecond"),
        );
        node.local.step_wall(HANDLING_WINDOW);
        tokio::time::advance(HANDLING_WINDOW).await;
    })
    .await;

    assert_eq!(
        pass,
        ReaperPass {
            kind: ExpiryKind::Dispatch,
            claimed: 2,
            deferred: 0,
            failed: 0,
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_pass_whose_claim_still_holds_its_entry_acknowledges_it_under_its_own_claim() {
    let node = Node::queued().await;
    node.advance(CLAIM_GRACE);
    let gate = node.fixture.backend.hold_next_call_read();
    let reapers = node.reapers();

    let (pass, ()) = tokio::join!(
        async {
            reapers
                .pass(ExpiryKind::Queue)
                .await
                .expect("the reaper claims the due queue expiry")
        },
        async {
            gate.entered().await;
            node.advance(CALL_TIMEOUT.saturating_sub(CLAIM_GRACE));
            gate.release();
        }
    );

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(
        node.fixture.attempt_entry(ExpiryKind::Queue),
        None,
        "the deadline had decided, so the Backend answered stale and the pass removed the entry it holds"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pass_whose_claim_lapsed_acknowledges_under_its_own_claim_and_leaves_the_entry_another_claim_took()
 {
    let node = Node::queued().await;
    node.advance(CLAIM_GRACE);
    let gate = node.fixture.backend.hold_next_call_read();
    let reapers = node.reapers();

    let (pass, taken) = tokio::join!(
        async {
            reapers
                .pass(ExpiryKind::Queue)
                .await
                .expect("the reaper claims the due queue expiry")
        },
        async {
            gate.entered().await;
            node.advance(CLAIM_TTL);
            let taken = node.claim(ExpiryKind::Queue).await;
            gate.release();
            taken
        }
    );

    assert_eq!(
        taken.len(),
        1,
        "another claim takes the entry once the pass's hold lapsed"
    );
    assert_eq!(
        (pass.claimed, pass.failed),
        (1, 0),
        "the pass handled its entry; the deadline had decided, so the Backend answered it stale"
    );
    assert!(
        node.fixture.attempt_entry(ExpiryKind::Queue).is_some(),
        "the stale pass acknowledged under its own claim, which does not hold the entry the other claim took"
    );
}

#[tokio::test]
async fn the_dispatch_reaper_dispatches_a_call_whose_admitting_node_never_did() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(DISPATCH_GRACE);

    let pass = node
        .reapers()
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the reaper claims the due watchdog");

    assert_eq!(
        pass,
        ReaperPass {
            kind: ExpiryKind::Dispatch,
            claimed: 1,
            deferred: 0,
            failed: 0,
        }
    );
    assert_eq!(node.state(), Some(CallState::Queued));
    assert_eq!(
        node.fixture.call_entry(ExpiryKind::Dispatch),
        None,
        "the dispatch removes the watchdog itself"
    );
    assert!(
        node.fixture.attempt_entry(ExpiryKind::Queue).is_some(),
        "the queued invocation has an expiry of its own now"
    );
}

#[tokio::test]
async fn the_queue_reaper_ends_the_attempt_of_an_invocation_nobody_claimed() {
    let node = Node::queued().await;
    node.advance(CLAIM_GRACE);

    let pass = node
        .reapers()
        .pass(ExpiryKind::Queue)
        .await
        .expect("the reaper claims the due queue expiry");

    assert_eq!(pass.claimed, 1);
    assert_eq!(pass.failed, 0);
    assert_eq!(
        node.outcome(),
        Some(Outcome {
            code: OutcomeCode::Overloaded.into(),
            ..Outcome::default()
        }),
        "a group that could have claimed it has a live registration; the Backend fills in the call id, \
         the attempts made and whether the call executed"
    );
    assert_eq!(node.fixture.attempt_entry(ExpiryKind::Queue), None);
}

#[tokio::test]
async fn the_queue_reaper_selects_the_group_its_draw_names_again_and_gives_the_invocation_the_claim_grace_of_its_node()
 {
    let node = Node::queued().await;
    node.advance(CLAIM_GRACE);
    let create: ostrel_gateway_proto::identifiers::OpId = "acme.orders.v1.Orders/Create"
        .parse()
        .expect("the test op is valid");
    let info = |name: &str, registrations: u32, credits: u64| ostrel_backend::types::GroupInfo {
        group: name.parse().expect("the test group name is valid"),
        live_registrations: registrations,
        advertised_credits: credits,
        running_attempts: 0,
        local_registrations: 0,
        local_credits: 0,
    };
    node.fixture.backend.set_members(
        &create,
        vec![info("eu", 2, 4), info("us", 3, 9), info("ap", 1, 2)],
    );
    let mut config = housekeeping();
    config.claim_grace = ostrel_config::ConfigDuration::from_secs(7);
    let second = GroupDraw { below: &|_bound| 1 };
    let reapers = Reapers::new(
        &node.fixture.backend,
        Dispatcher::new(
            &node.fixture.backend,
            &node.clock,
            asking_node(),
            &config,
            second,
        ),
        &config,
        shortest(),
    );
    let reselected_at = node.fixture.clock.now();

    let pass = reapers
        .pass(ExpiryKind::Queue)
        .await
        .expect("the reaper claims the due queue expiry");

    let record = node.fixture.record().await;
    assert_eq!(
        (
            pass.claimed,
            pass.failed,
            record.branches[0].queued_group.clone(),
            node.fixture
                .attempt_entry(ExpiryKind::Queue)
                .map(|(_, due)| due),
        ),
        (
            1,
            0,
            Some("ap".parse().expect("the test group name is valid")),
            Some(
                Ts::try_from(reselected_at.unix_micros() + 7_000_000)
                    .expect("the test instant is valid")
            ),
        ),
        "the draw named the second of us and ap, and the new expiry is the node's claim grace after Backend time"
    );
}

#[tokio::test]
async fn the_call_deadline_reaper_ends_a_call_at_its_deadline() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);

    let pass = node
        .reapers()
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the reaper claims the due deadline");

    assert_eq!(pass.claimed, 1);
    assert_eq!(
        node.outcome(),
        Some(outcome_of(
            OutcomeCode::DeadlineExceeded,
            Executed::No,
            0,
            node.call_id()
        ))
    );
    assert_eq!(node.fixture.call_entry(ExpiryKind::CallDeadline), None);
}

#[tokio::test]
async fn the_attempt_lease_reaper_ends_an_attempt_whose_responder_went_away() {
    let node = Node::running(OUTLIVES_THE_LEASE).await;
    node.advance(PAST_THE_LEASE);

    let pass = node
        .reapers()
        .pass(ExpiryKind::AttemptLease)
        .await
        .expect("the reaper claims the due lease");

    assert_eq!(pass.claimed, 1);
    assert_eq!(
        node.outcome(),
        Some(outcome_of(
            OutcomeCode::ResponderLost,
            Executed::Unknown,
            1,
            node.call_id()
        ))
    );
    assert_eq!(node.fixture.attempt_entry(ExpiryKind::AttemptLease), None);
}

#[tokio::test]
async fn the_stop_grace_reaper_gives_up_on_an_attempt_that_kept_running() {
    let node = Node::running(CallSettings {
        stop_grace: Some(STOP_GRACE),
        ..CallSettings::default()
    })
    .await;
    node.cancel().await;
    node.advance(STOP_GRACE);

    let pass = node
        .reapers()
        .pass(ExpiryKind::StopGrace)
        .await
        .expect("the reaper claims the due stop grace");

    assert_eq!(pass.claimed, 1);
    assert_eq!(
        node.outcome().map(|outcome| outcome.code()),
        Some(OutcomeCode::Cancelled),
        "the outcome the cancel decided becomes final when the attempt is given up"
    );
    assert_eq!(node.fixture.attempt_entry(ExpiryKind::StopGrace), None);
}

#[tokio::test]
async fn the_attempt_timeout_reaper_stops_an_attempt_that_outlived_its_timeout() {
    let node = Node::of(
        CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            policy.attempt_timeout_ms = Some(20_000);
        })
        .await,
    )
    .await;
    node.advance(Duration::from_secs(21));

    let pass = node
        .reapers()
        .pass(ExpiryKind::AttemptTimeout)
        .await
        .expect("the reaper claims the due attempt timeout");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(node.state(), Some(CallState::Running));
    assert_eq!(
        node.fixture
            .backend
            .pending_outcome_of(&node.call_id())
            .map(|outcome| (outcome.code(), outcome.detail_code)),
        Some((OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT".to_owned()))
    );
    assert_eq!(node.fixture.attempt_entry(ExpiryKind::AttemptTimeout), None);
}

#[tokio::test]
async fn the_progress_reaper_stops_an_attempt_that_reported_no_progress_within_its_interval() {
    let node = Node::of(
        CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            policy.progress_interval_ms = Some(10_000);
        })
        .await,
    )
    .await;
    node.advance(Duration::from_secs(10));

    let pass = node
        .reapers()
        .pass(ExpiryKind::Progress)
        .await
        .expect("the reaper claims the due progress entry");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(node.state(), Some(CallState::Running));
    assert_eq!(
        node.fixture
            .backend
            .pending_outcome_of(&node.call_id())
            .map(|outcome| (outcome.code(), outcome.detail_code)),
        Some((OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT".to_owned()))
    );
    assert_eq!(node.fixture.attempt_entry(ExpiryKind::Progress), None);
}

/// The retry time the call waits for, as its `RetryDue` entry holds it.
fn retry_time_of(node: &Node) -> Option<Ts> {
    node.fixture
        .backend
        .expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: node.call_id(),
                branch: Branch::Unicast,
            },
        )
        .map(|(_, due_at)| due_at)
}

#[tokio::test]
async fn the_attempt_lease_reaper_redelivers_with_the_one_id_the_span_id_draw_of_its_node_gives() {
    let node =
        Node::of(CallFixture::running_with(OUTLIVES_THE_LEASE, at_least_once(1)).await).await;
    node.advance(PAST_THE_LEASE);
    let next = AtomicU64::new(40);
    let draw = crate::span_id_draw::SpanIdDraw {
        below: &|_bound| next.fetch_add(1, Ordering::SeqCst),
    };
    let reapers = Reapers::new(
        &node.fixture.backend,
        Dispatcher::new(
            &node.fixture.backend,
            &node.clock,
            asking_node(),
            &housekeeping(),
            first_group(),
        )
        .drawing_span_ids_by(draw),
        &housekeeping(),
        shortest(),
    );

    let pass = reapers
        .pass(ExpiryKind::AttemptLease)
        .await
        .expect("the reaper claims the due lease");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    let record = node
        .fixture
        .backend
        .call(&node.call_id())
        .await
        .expect("the call is read")
        .expect("the call exists");
    let redelivered = record.branches[0]
        .dispatched
        .iter()
        .find(|dispatched| dispatched.attempt.get() == 2)
        .map(|dispatched| dispatched.span_id);
    assert_eq!(
        redelivered,
        Some(ostrel_backend::types::SpanId::from_nonzero(
            std::num::NonZeroU64::new(41).expect("forty-one is not zero")
        )),
        "the second attempt has the id the reaper's dispatcher drew"
    );
    assert_eq!(next.load(Ordering::SeqCst), 41, "the draw is asked once");
}

#[tokio::test]
async fn the_attempt_lease_reaper_retries_at_the_time_the_draw_of_its_node_gives() {
    let node = Node::of(
        CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            at_least_once(0)(policy);
            retrying(2, &[RetryOn::ResponderLost])(policy);
            jittered_fully(policy);
        })
        .await,
    )
    .await;
    node.advance(PAST_THE_LEASE);

    let pass = node
        .reapers_backing_off_a_quarter_second()
        .pass(ExpiryKind::AttemptLease)
        .await
        .expect("the reaper claims the due lease");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(
        retry_time_of(&node),
        Some(a_quarter_second_after(node.fixture.clock.now()))
    );
}

#[tokio::test]
async fn the_attempt_timeout_reaper_retries_at_the_time_the_draw_of_its_node_gives() {
    let node = Node::of(
        CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            policy.attempt_timeout_ms = Some(20_000);
            at_least_once(0)(policy);
            retrying(2, &[RetryOn::AttemptTimeout])(policy);
            jittered_fully(policy);
        })
        .await,
    )
    .await;
    node.advance(Duration::from_secs(21));

    let pass = node
        .reapers_backing_off_a_quarter_second()
        .pass(ExpiryKind::AttemptTimeout)
        .await
        .expect("the reaper claims the due attempt timeout");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(
        retry_time_of(&node),
        Some(a_quarter_second_after(node.fixture.clock.now()))
    );
}

#[tokio::test]
async fn the_progress_reaper_retries_at_the_time_the_draw_of_its_node_gives() {
    let node = Node::of(
        CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            policy.progress_interval_ms = Some(10_000);
            at_least_once(0)(policy);
            retrying(2, &[RetryOn::ResponderFailed])(policy);
            jittered_fully(policy);
        })
        .await,
    )
    .await;
    node.advance(Duration::from_secs(10));

    let pass = node
        .reapers_backing_off_a_quarter_second()
        .pass(ExpiryKind::Progress)
        .await
        .expect("the reaper claims the due progress entry");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(
        retry_time_of(&node),
        Some(a_quarter_second_after(node.fixture.clock.now()))
    );
}

#[tokio::test]
async fn the_queue_reaper_retries_at_the_time_the_draw_of_its_node_gives() {
    let node = Node::of(
        CallFixture::admitted_with(CallSettings::default(), |policy| {
            retrying(2, &[RetryOn::Overloaded])(policy);
            jittered_fully(policy);
        })
        .await,
    )
    .await;
    node.advance(DISPATCH_GRACE);
    let dispatched = node
        .reapers()
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the watchdog dispatches the call");
    assert_eq!(dispatched.claimed, 1);
    node.advance(CLAIM_GRACE);

    let pass = node
        .reapers_backing_off_a_quarter_second()
        .pass(ExpiryKind::Queue)
        .await
        .expect("the reaper claims the due queue expiry");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(
        retry_time_of(&node),
        Some(a_quarter_second_after(node.fixture.clock.now()))
    );
}

#[tokio::test]
async fn the_progress_reaper_leaves_an_attempt_whose_progress_is_not_due() {
    let node = Node::of(
        CallFixture::running_with(OUTLIVES_THE_LEASE, |policy| {
            policy.progress_interval_ms = Some(10_000);
        })
        .await,
    )
    .await;
    node.advance(Duration::from_secs(9));

    let pass = node
        .reapers()
        .pass(ExpiryKind::Progress)
        .await
        .expect("nothing is due");

    assert_eq!((pass.claimed, pass.failed), (0, 0));
    assert_eq!(
        node.fixture.backend.pending_outcome_of(&node.call_id()),
        None
    );
}

#[tokio::test]
async fn the_node_lease_reaper_gives_up_the_lease_of_a_node_that_stopped_heartbeating() {
    let node = Node::admitted(CallSettings::default()).await;
    let dead = NodeInfo {
        node_id: NodeId::generate(),
        version: "0.1.0".to_owned(),
        started_at: node.fixture.clock.now(),
        counts: None,
        lease_ends_at: None,
    };
    NodeLease::new(&node.fixture.backend, &*node.local, dead.clone())
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");
    node.advance(LEASE_TTL);

    let pass = node
        .reapers()
        .pass(ExpiryKind::NodeLease)
        .await
        .expect("the reaper claims the due lease");

    assert_eq!(pass.claimed, 1);
    assert_eq!(pass.failed, 0);
    assert_eq!(
        node.fixture
            .backend
            .expiry_entry(ExpiryKind::NodeLease, &ExpirySubject::Node(dead.node_id)),
        None,
        "the lease of a node nobody renews is acknowledged away"
    );
}

#[tokio::test]
async fn the_loss_of_a_node_is_logged_under_a_field_the_node_id_of_the_log_line_cannot_replace() {
    let (logs, _logger) = logging();
    let node = Node::admitted(CallSettings::default()).await;
    let dead = NodeInfo {
        node_id: NodeId::generate(),
        version: "0.1.0".to_owned(),
        started_at: node.fixture.clock.now(),
        counts: None,
        lease_ends_at: None,
    };
    NodeLease::new(&node.fixture.backend, &*node.local, dead.clone())
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");
    node.advance(LEASE_TTL);

    node.reapers()
        .pass(ExpiryKind::NodeLease)
        .await
        .expect("the reaper claims the due lease");

    let line = logs
        .line_with("a node stopped heartbeating")
        .expect("the loss of a node is logged");
    assert!(
        line.contains(&format!("lost_node_id={}", dead.node_id)),
        "the line names the lost node under its own field, because `node_id` is the emitting node's: {line}"
    );
}

#[tokio::test]
async fn a_pass_claims_at_most_the_reaper_batch_and_hides_what_it_claimed() {
    let node = Node::admitted(CallSettings::default()).await;
    node.fixture
        .backend
        .admit(new_call(CallSettings::default(), node.fixture.clock.now()))
        .await
        .expect("the second test call is admitted");
    node.advance(PAST_THE_DEADLINE);
    let batching = HousekeepingConfig {
        reaper_batch: 1,
        ..housekeeping()
    };

    let first = node
        .reaping(&batching, shortest())
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the reaper claims one of the two due deadlines");
    let second = node
        .reaping(&batching, shortest())
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the reaper claims the other");
    let third = node
        .reaping(&batching, shortest())
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("both deadlines are handled");

    assert_eq!(first.claimed, 1);
    assert_eq!(second.claimed, 1);
    assert_eq!(third.claimed, 0, "a handled entry is gone, not re-claimed");
}

#[tokio::test]
async fn an_entry_a_claim_hides_is_left_to_the_reaper_that_claimed_it() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    let claimed = node.claim(ExpiryKind::CallDeadline).await;

    let pass = node
        .reapers()
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the reaper claims nothing");

    assert_eq!(claimed.len(), 1);
    assert_eq!(pass.claimed, 0, "no two reapers handle one entry at once");
    assert_eq!(node.state(), Some(CallState::Admitted));
}

#[tokio::test]
async fn an_entry_whose_reaper_died_comes_due_again_after_the_claim_ttl() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    let claimed = node.claim(ExpiryKind::CallDeadline).await;

    node.advance(CLAIM_TTL);
    let pass = node
        .reapers()
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the entry is claimable again");

    assert_eq!(claimed.len(), 1);
    assert_eq!(pass.claimed, 1);
    assert_eq!(pass.failed, 0);
    assert_eq!(
        node.outcome(),
        Some(outcome_of(
            OutcomeCode::DeadlineExceeded,
            Executed::No,
            0,
            node.call_id()
        )),
        "the node that picks the entry up carries the transition out"
    );
}

#[test]
fn two_reapers_racing_over_one_entry_make_one_transition() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a test runtime starts");
    let fixture = runtime.block_on(CallFixture::admitted(CallSettings::default()));
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");
    let claimed = runtime.block_on(async {
        let first = fixture
            .backend
            .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 1, CLAIM_TTL)
            .await
            .expect("the first node claims the due deadline");
        fixture
            .clock
            .advance(CLAIM_TTL)
            .expect("the test clock stays in range");
        let second = fixture
            .backend
            .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 1, CLAIM_TTL)
            .await
            .expect("the second node claims it after the claim ttl");
        assert_eq!(first, second, "both nodes hold the same entry");
        second
    });
    assert_eq!(claimed.len(), 1, "the call has one deadline entry");
    let start = Barrier::new(2);

    let handled: Vec<Handled> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .build()
                        .expect("a reaper runtime starts");
                    runtime.block_on(async {
                        let local = local_clock();
                        let clock = NodeClock::sync(local as Arc<dyn Clock>, &fixture.backend)
                            .await
                            .expect("the fake Backend answers its time");
                        let backend = &fixture.backend;
                        let housekeeping = housekeeping();
                        let dispatcher = Dispatcher::new(
                            backend,
                            &clock,
                            asking_node(),
                            &housekeeping,
                            first_group(),
                        );
                        let reapers = Reapers::new(backend, dispatcher, &housekeeping, shortest());
                        start.wait();
                        reapers.handle(&unclaimed(), &claimed[0]).await
                    })
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| {
                thread
                    .join()
                    .expect("the reaper thread finishes")
                    .expect("the reaper handles the entry")
            })
            .collect()
    });

    assert_eq!(
        handled
            .iter()
            .filter(|handled| **handled == Handled::DeadlineReached(DeadlineReached::Applied))
            .count(),
        1,
        "the Backend owns the atomicity: {handled:?}"
    );
    assert_eq!(
        handled
            .iter()
            .filter(|handled| **handled == Handled::DeadlineReached(DeadlineReached::Stale))
            .count(),
        1,
        "the reaper that lost is told so: {handled:?}"
    );
    assert_eq!(
        fixture
            .backend
            .outcome_of(&fixture.call_id)
            .map(|outcome| outcome.code()),
        Some(OutcomeCode::DeadlineExceeded)
    );
    assert_eq!(
        fixture.backend.expiry_entry(
            ExpiryKind::CallDeadline,
            &ExpirySubject::Call(fixture.call_id)
        ),
        None,
        "the entry is gone, whichever node removed it"
    );
}

#[tokio::test]
async fn an_idle_entry_of_a_call_that_is_not_a_stream_is_refused_by_the_backend_and_touches_nothing()
 {
    let node = Node::running(OUTLIVES_THE_LEASE).await;
    let id = ExpiryId::try_from("entry-1").expect("the test entry id is not empty");
    let entry = Expired::new(
        id,
        ExpiryKind::StreamIdle,
        ExpirySubject::Call(node.call_id()),
    )
    .expect("the subject matches the kind");

    let refused = node.reapers().handle(&unclaimed(), &entry).await;

    assert!(
        matches!(
            refused,
            Err(ReaperError::Backend(BackendError::Invalid { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(
        node.state(),
        Some(CallState::Running),
        "nothing was touched"
    );
}

#[tokio::test]
async fn a_pass_counts_the_entry_it_could_not_handle_and_handles_the_rest() {
    let node = Node::admitted(CallSettings::default()).await;
    node.fixture
        .backend
        .admit(new_call(CallSettings::default(), node.fixture.clock.now()))
        .await
        .expect("the second test call is admitted");
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let pass = node
        .reapers()
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the claim itself succeeded");

    assert_eq!(
        pass,
        ReaperPass {
            kind: ExpiryKind::CallDeadline,
            claimed: 2,
            deferred: 0,
            failed: 1,
        },
        "one entry's transition failed; the other was handled"
    );
}

#[tokio::test]
async fn a_claim_the_backend_refused_is_reported() {
    let node = Node::admitted(CallSettings::default()).await;
    node.fixture.backend.fail(FailingMethod::ClaimExpired, 1);

    let failed = node.reapers().pass(ExpiryKind::CallDeadline).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
}

#[tokio::test]
async fn a_reaper_whose_batch_is_zero_is_refused_by_the_backend() {
    let node = Node::admitted(CallSettings::default()).await;
    let batchless = HousekeepingConfig {
        reaper_batch: 0,
        ..housekeeping()
    };

    let failed = node
        .reaping(&batchless, shortest())
        .pass(ExpiryKind::CallDeadline)
        .await;

    assert!(
        matches!(failed, Err(BackendError::Invalid { .. })),
        "{failed:?}"
    );
}

const A_MICROSECOND: Duration = Duration::from_micros(1);
/// The interval of the test config, a fifth shorter and longer than which its jittered waits fall.
const SHORTEST_WAIT: Duration = Duration::from_millis(800);
const A_MICROSECOND_SHORT_OF_THE_SHORTEST: Duration = Duration::from_micros(799_999);
const A_MICROSECOND_SHORT_OF_THE_LONGEST: Duration = Duration::from_micros(1_199_999);

impl Node {
    /// How many claims of `kind` the Backend received since the last time this was asked.
    fn claims_of(&self, kind: ExpiryKind) -> usize {
        self.fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::ClaimExpired { kind: claimed, .. } if *claimed == kind))
            .count()
    }

    /// Runs the reaper of `kind` until its clock has been moved by `by` and the pass that moved it to is over,
    /// which is when the reaper waits on the clock again.
    async fn through_one_pass(&self, reapers: &Reapers<'_>, kind: ExpiryKind, by: Duration) {
        let stop = tokio::sync::Notify::new();
        let scenario = async {
            until_waiting_on(self.local.wall(), "the reaper").await;
            self.advance(by);
            until_waiting_on(self.local.wall(), "the reaper after its pass").await;
            stop.notify_one();
        };
        tokio::join!(reapers.run_until(kind, stop.notified()), scenario);
    }
}

#[tokio::test(start_paused = true)]
async fn a_reaper_passes_once_a_jittered_interval() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);

    node.through_one_pass(&node.reapers(), ExpiryKind::CallDeadline, SHORTEST_WAIT)
        .await;

    assert_eq!(
        node.claims(),
        1,
        "one pass, a fifth of the one second interval early"
    );
    assert_eq!(node.state(), Some(CallState::Completed));
}

#[tokio::test(start_paused = true)]
async fn every_reaper_waits_on_the_clock_and_passes_when_the_clock_reaches_its_instant() {
    for kind in Reapers::KINDS {
        let node = Node::admitted(CallSettings::default()).await;
        let reapers = node.reapers();
        let stop = tokio::sync::Notify::new();
        let scenario = async {
            until_waiting_on(node.local.wall(), &format!("the {kind} reaper")).await;
            let mut claims = vec![node.claims_of(kind)];
            node.advance(A_MICROSECOND_SHORT_OF_THE_SHORTEST);
            claims.push(node.claims_of(kind));
            assert_eq!(
                node.local.wall().sleepers(),
                1,
                "the {kind} reaper is still waiting, unwoken"
            );
            node.advance(A_MICROSECOND);
            until_waiting_on(
                node.local.wall(),
                &format!("the {kind} reaper after its pass"),
            )
            .await;
            claims.push(node.claims_of(kind));
            node.advance(A_MICROSECOND_SHORT_OF_THE_SHORTEST);
            claims.push(node.claims_of(kind));
            assert_eq!(
                node.local.wall().sleepers(),
                1,
                "the {kind} reaper is still waiting, unwoken"
            );
            node.advance(A_MICROSECOND);
            until_waiting_on(
                node.local.wall(),
                &format!("the {kind} reaper after its second pass"),
            )
            .await;
            claims.push(node.claims_of(kind));
            stop.notify_one();
            claims
        };

        let ((), claims) = tokio::join!(reapers.run_until(kind, stop.notified()), scenario);

        assert_eq!(
            claims,
            [0, 0, 1, 0, 1],
            "the {kind} reaper claims once at the instant its wait ends and again a wait after the start of that pass, never while the clock stands still or a microsecond short"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_reaper_whose_jitter_is_longest_passes_when_the_clock_reaches_the_interval_a_fifth_long()
{
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    let reapers = node.reaping(&housekeeping(), longest());
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(node.local.wall(), "the reaper").await;
        node.advance(A_MICROSECOND_SHORT_OF_THE_LONGEST);
        let short = node.claims();
        assert_eq!(
            node.local.wall().sleepers(),
            1,
            "the reaper is still waiting, unwoken"
        );
        node.advance(A_MICROSECOND);
        until_waiting_on(node.local.wall(), "the reaper after its pass").await;
        let reached = node.claims();
        stop.notify_one();
        (short, reached)
    };

    let ((), claimed) = tokio::join!(
        reapers.run_until(ExpiryKind::CallDeadline, stop.notified()),
        scenario
    );

    assert_eq!(claimed, (0, 1));
    assert_eq!(node.state(), Some(CallState::Completed));
}

#[tokio::test(start_paused = true)]
async fn a_reaper_told_to_stop_while_it_waits_ends_without_a_tick() {
    let node = Node::admitted(CallSettings::default()).await;
    node.fixture.backend.take_calls();

    node.reapers()
        .run_until(ExpiryKind::CallDeadline, std::future::ready(()))
        .await;

    assert_eq!(node.claims(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_reaper_whose_claim_failed_claims_again_at_its_next_pass() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture.backend.fail(FailingMethod::ClaimExpired, 1);
    let reapers = node.reapers();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(node.local.wall(), "the reaper").await;
        node.advance(SHORTEST_WAIT);
        until_waiting_on(node.local.wall(), "the reaper after its failed pass").await;
        let failed = node.state();
        node.advance(SHORTEST_WAIT);
        until_waiting_on(node.local.wall(), "the reaper after its second pass").await;
        stop.notify_one();
        failed
    };

    let ((), after_the_failure) = tokio::join!(
        reapers.run_until(ExpiryKind::CallDeadline, stop.notified()),
        scenario
    );

    assert_eq!(after_the_failure, Some(CallState::Admitted));
    assert_eq!(
        node.claims(),
        2,
        "a Backend that failed once is tried again"
    );
    assert_eq!(
        node.state(),
        Some(CallState::Completed),
        "the pass after the failed one handled the deadline"
    );
}

#[tokio::test(start_paused = true)]
async fn two_reapers_with_different_jitters_do_not_pass_together() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    let reapers = node.reaping(&housekeeping(), longest());
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(node.local.wall(), "the reaper").await;
        node.advance(SHORTEST_WAIT);
        assert_eq!(
            node.local.wall().sleepers(),
            1,
            "the clock stopped short of this reaper's wait, so it still sleeps"
        );
        stop.notify_one();
    };

    tokio::join!(
        reapers.run_until(ExpiryKind::CallDeadline, stop.notified()),
        scenario
    );

    assert_eq!(
        node.claims(),
        0,
        "this reaper's wait is a fifth of the interval late, so it has not passed where the other had"
    );
    assert_eq!(node.state(), Some(CallState::Admitted));
}

#[tokio::test(start_paused = true)]
async fn a_reaper_told_to_stop_leaves_what_it_claimed_to_the_next_one() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    let claimed = node.claim(ExpiryKind::CallDeadline).await;

    node.through_one_pass(&node.reapers(), ExpiryKind::CallDeadline, SHORTEST_WAIT)
        .await;

    assert_eq!(claimed.len(), 1);
    assert_eq!(
        node.state(),
        Some(CallState::Admitted),
        "the entry the node that stopped had claimed is still hidden"
    );
    node.advance(CLAIM_TTL);
    let after = node
        .reapers()
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the entry is claimable again");
    assert_eq!(
        after.claimed, 1,
        "a shutdown leaves an entry exactly as a node that died does"
    );
    assert_eq!(node.state(), Some(CallState::Completed));
}

/// Moves both clocks on in `step`s for as long as the test runs, so that Backend time follows tokio's.
async fn ticking(node: &Node, step: Duration) {
    loop {
        tokio::time::sleep(step).await;
        node.advance(step);
    }
}

#[tokio::test(start_paused = true)]
async fn every_expiry_fires_and_a_waiting_party_converges_without_any_notification() {
    let node = Node::admitted(CallSettings::default()).await;
    assert!(
        !node.fixture.backend.capabilities().notifications,
        "the fake Backend publishes no notification at all"
    );
    let attachments = Attachments::new(
        &node.fixture.backend,
        &node.clock,
        CallAuthz::new(&node.fixture.latest, &node.cel, &node.defaults),
        &housekeeping(),
    );
    let attachment = Attachment::new(node.call_id(), node.fixture.deadline);
    let reapers = node.reapers();

    let answered: Option<Finished> = tokio::select! {
        () = ticking(&node, Duration::from_millis(100)) => None,
        () = reapers.run_until(ExpiryKind::Dispatch, std::future::pending()) => None,
        () = reapers.run_until(ExpiryKind::Queue, std::future::pending()) => None,
        () = reapers.run_until(ExpiryKind::CallDeadline, std::future::pending()) => None,
        answer = attachments.wait(&attachment) => Some(answer.expect("the party is answered")),
    };

    assert_eq!(
        answered.map(|finished| finished.outcome.code()),
        Some(OutcomeCode::Overloaded),
        "the watchdog dispatched the call and the queue expiry ended it, with nothing but polling"
    );
    assert_eq!(
        Subscriptions::of_node(node.fixture.backend.capabilities(), node.fixture.node_id).always(),
        Vec::new(),
        "a node on this Backend subscribes to nothing, so only its own reads can reach it"
    );
}

#[tokio::test]
async fn a_due_entry_a_handler_could_not_handle_is_logged_in_the_context_of_its_call() {
    let (logs, _logger) = logging();
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    node.reapers()
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the claim itself succeeded");

    let line = logs
        .line_with("a due entry was not handled")
        .expect("the entry that failed is logged");
    assert!(
        line.contains(&format!("call{{call_id={}", node.call_id())),
        "the line is in the context of the call: {line}"
    );
}

#[tokio::test]
async fn a_due_entry_of_an_attempt_is_logged_with_the_attempt_it_names() {
    let (logs, _logger) = logging();
    let node = Node::running(CallSettings::default()).await;
    node.advance(PAST_THE_LEASE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    node.reapers()
        .pass(ExpiryKind::AttemptLease)
        .await
        .expect("the claim itself succeeded");

    let line = logs
        .line_with("a due entry was not handled")
        .expect("the entry that failed is logged");
    assert!(
        line.contains(&format!("call{{call_id={} attempt=1", node.call_id())),
        "the line is in the context of the call and its attempt: {line}"
    );
}

#[test]
fn the_work_on_a_lost_node_runs_in_no_call_span_and_the_work_on_a_call_in_its_own() {
    let (_logs, _logger) = logging();

    let of_a_node = call_span(&ExpirySubject::Node(NodeId::generate()));
    let of_a_call = call_span(&ExpirySubject::Call(CallId::generate()));

    assert!(of_a_node.is_none(), "a node is no call's");
    assert!(!of_a_call.is_none(), "a call has its own");
}

#[tokio::test]
async fn the_retry_reaper_dispatches_the_attempt_a_due_retry_waited_for() {
    use ostrel_backend::types::GroupInfo;
    use ostrel_gateway_proto::ostrel::RetryOn;

    use crate::test_support::{op, retrying};

    let node = Node::of(
        CallFixture::admitted_with(OUTLIVES_THE_LEASE, retrying(2, &[RetryOn::NoResponders])).await,
    )
    .await;
    let create = op("acme.orders.v1.Orders/Create");
    node.fixture.backend.set_members(&create, Vec::new());
    node.advance(DISPATCH_GRACE);
    node.reapers()
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the watchdog ends the first attempt");
    assert_eq!(node.state(), Some(CallState::Backoff));
    node.fixture.backend.set_members(
        &create,
        vec![GroupInfo {
            group: "eu".parse().expect("the test group name is valid"),
            live_registrations: 1,
            advertised_credits: 4,
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }],
    );
    node.advance(Duration::from_secs(1));

    let pass = node
        .reapers()
        .pass(ExpiryKind::RetryDue)
        .await
        .expect("the reaper claims the due retry");

    assert_eq!((pass.claimed, pass.failed), (1, 0));
    assert_eq!(node.state(), Some(CallState::Queued));
}

fn counting() -> Arc<Metrics> {
    Arc::new(Metrics::new(
        NodeId::generate(),
        true,
        &BuildInfo {
            version: "1.2.3",
            protocol: "ostrel.gateway.v1",
        },
    ))
}

/// The passes of the reaper of `kind` the metrics have counted, none when no pass was.
fn passes_over(metrics: &Metrics, kind: &str) -> Option<f64> {
    metrics
        .render()
        .lines()
        .find(|line| {
            line.starts_with("ostrel_reaper_passes_total{")
                && line.contains(&format!("kind=\"{kind}\""))
        })
        .and_then(|line| line.rsplit(' ').next())
        .and_then(|value| value.parse().ok())
}

#[tokio::test]
async fn a_pass_is_counted_when_its_entries_are_handled_and_not_when_its_claim_is_answered() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(DISPATCH_GRACE);
    let metrics = counting();
    let reapers = node.reapers().measured_by(Arc::clone(&metrics));
    let handler_read = node.fixture.backend.hold_next_call_read();

    let (counted_while_handling, pass) = tokio::join!(
        async {
            handler_read.entered().await;
            let counted = passes_over(&metrics, "dispatch");
            handler_read.release();
            counted
        },
        reapers.pass(ExpiryKind::Dispatch)
    );

    assert_eq!(counted_while_handling, None);
    assert_eq!(pass.expect("the pass claims").claimed, 1);
    assert_eq!(passes_over(&metrics, "dispatch"), Some(1.0));
}

#[tokio::test]
async fn a_pass_that_found_nothing_due_is_counted_when_it_is_over() {
    let node = Node::admitted(CallSettings::default()).await;
    let metrics = counting();
    let reapers = node.reapers().measured_by(Arc::clone(&metrics));

    let pass = reapers.pass(ExpiryKind::Dispatch).await;

    assert_eq!(pass.expect("the pass claims").claimed, 0);
    assert_eq!(passes_over(&metrics, "dispatch"), Some(1.0));
    assert_eq!(passes_over(&metrics, "queue"), None);
}

#[tokio::test]
async fn a_pass_whose_claim_failed_is_not_counted_and_the_next_one_is() {
    let node = Node::admitted(CallSettings::default()).await;
    let metrics = counting();
    let reapers = node.reapers().measured_by(Arc::clone(&metrics));
    node.fixture.backend.fail(FailingMethod::ClaimExpired, 1);

    let failed = reapers.pass(ExpiryKind::Dispatch).await;
    let after_the_failure = passes_over(&metrics, "dispatch");
    reapers
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the next claim is answered");

    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(after_the_failure, None);
    assert_eq!(passes_over(&metrics, "dispatch"), Some(1.0));
}

#[tokio::test]
async fn a_pass_whose_handler_failed_is_counted_since_it_handled_what_it_could() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(DISPATCH_GRACE);
    let metrics = counting();
    let reapers = node.reapers().measured_by(Arc::clone(&metrics));
    node.fixture.backend.fail(FailingMethod::Call, 1);

    let pass = reapers
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the pass claims");

    assert_eq!((pass.claimed, pass.failed), (1, 1));
    assert_eq!(passes_over(&metrics, "dispatch"), Some(1.0));
}

#[tokio::test(start_paused = true)]
async fn a_pass_that_deferred_an_entry_is_not_counted_and_the_pass_that_handles_it_is() {
    let node = Node::admitted(OUTLIVES_THE_LEASE).await;
    let other = new_call(
        OUTLIVES_THE_LEASE,
        Ts::try_from(node.fixture.backend.now_micros()).expect("the test instant is valid"),
    );
    node.fixture
        .backend
        .admit(other)
        .await
        .expect("the second call is admitted");
    node.advance(DISPATCH_GRACE);
    let gate = node.fixture.backend.hold_next_call_read();
    let metrics = counting();
    let reapers = node.reapers().measured_by(Arc::clone(&metrics));

    let (deferring, ()) = tokio::join!(
        async {
            reapers
                .pass(ExpiryKind::Dispatch)
                .await
                .expect("the reaper claims the due watchdogs")
        },
        async {
            gate.entered().await;
            node.local.pass_monotonic_only(HANDLING_WINDOW);
            gate.release();
        }
    );
    let counted_after_deferring = passes_over(&metrics, "dispatch");
    node.advance(CLAIM_TTL);
    let handling = reapers
        .pass(ExpiryKind::Dispatch)
        .await
        .expect("the reaper claims the deferred entry again");

    assert_eq!((deferring.claimed, deferring.deferred), (2, 1));
    assert_eq!(
        counted_after_deferring, None,
        "an entry the pass never handled leaves a negative check of what the pass did nothing to"
    );
    assert_eq!((handling.claimed, handling.deferred), (1, 0));
    assert_eq!(passes_over(&metrics, "dispatch"), Some(1.0));
}

#[tokio::test(start_paused = true)]
async fn a_pass_that_left_claimed_entries_unhandled_for_want_of_time_says_so_naming_them() {
    let (logs, _logger) = logging();
    let node = Node::admitted(OUTLIVES_THE_LEASE).await;
    let other = new_call(
        OUTLIVES_THE_LEASE,
        Ts::try_from(node.fixture.backend.now_micros()).expect("the test instant is valid"),
    );
    let other_id = other.call_id;
    node.fixture
        .backend
        .admit(other)
        .await
        .expect("the second call is admitted");
    node.advance(DISPATCH_GRACE);
    let gate = node.fixture.backend.hold_next_call_read();

    let reapers = node.reapers();
    let (pass, ()) = tokio::join!(
        async {
            reapers
                .pass(ExpiryKind::Dispatch)
                .await
                .expect("the reaper claims the due watchdogs")
        },
        async {
            gate.entered().await;
            node.local.pass_monotonic_only(HANDLING_WINDOW);
            gate.release();
        }
    );

    assert_eq!((pass.claimed, pass.deferred), (2, 1));
    let left = [node.fixture.call_id, other_id]
        .into_iter()
        .find(|id| node.fixture.backend.state_of(id) == Some(CallState::Admitted))
        .expect("one call is left admitted");
    let said = logs.lines_with("a pass left claimed entries unhandled");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("WARN"), "{}", said[0]);
    assert!(said[0].contains("kind=Dispatch"), "{}", said[0]);
    assert!(said[0].contains(&left.to_string()), "{}", said[0]);
}

fn claim_ids_of(calls: &[FakeCall]) -> Vec<ClaimId> {
    calls
        .iter()
        .filter_map(|call| {
            if let FakeCall::ClaimExpired { claim_id, .. } = call {
                Some(claim_id.clone())
            } else {
                None
            }
        })
        .collect()
}

fn released_by(calls: &[FakeCall]) -> Vec<(ExpiryKind, ClaimId)> {
    calls
        .iter()
        .filter_map(|call| {
            if let FakeCall::ReleaseExpired { kind, claim_id } = call {
                Some((*kind, claim_id.clone()))
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_is_repeated_with_its_id_and_its_entries_are_handled_at_once()
{
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    let lost = reapers.pass(ExpiryKind::CallDeadline).await;
    let state_after_the_lost_answer = node.state();
    let repeated = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the repeat is answered");

    assert!(
        matches!(lost, Err(BackendError::Ambiguous { .. })),
        "{lost:?}"
    );
    assert_eq!(state_after_the_lost_answer, Some(CallState::Admitted));
    assert_eq!(
        repeated,
        ReaperPass {
            kind: ExpiryKind::CallDeadline,
            claimed: 1,
            deferred: 0,
            failed: 0,
        },
        "the repeat returns the entry the lost answer carried, with no claim ttl passing"
    );
    assert_eq!(node.state(), Some(CallState::Completed));
    let ids = claim_ids_of(&node.fixture.backend.take_calls());
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1], "the repeat is the same claim");
}

#[tokio::test]
async fn a_claim_the_backend_never_received_is_not_repeated_but_claimed_under_a_new_id() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture.backend.fail(FailingMethod::ClaimExpired, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    let refused = reapers.pass(ExpiryKind::CallDeadline).await;
    reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the next claim is answered");

    assert!(
        matches!(refused, Err(BackendError::NotExecuted { .. })),
        "{refused:?}"
    );
    let ids = claim_ids_of(&node.fixture.backend.take_calls());
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

#[tokio::test]
async fn a_claim_that_was_answered_is_not_repeated_by_the_next_pass() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap();
    reapers.pass(ExpiryKind::CallDeadline).await.unwrap();

    let ids = claim_ids_of(&node.fixture.backend.take_calls());
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
}

#[tokio::test]
async fn the_claims_of_two_kinds_a_node_repeats_are_independent() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    reapers.pass(ExpiryKind::Dispatch).await.unwrap();
    reapers.pass(ExpiryKind::CallDeadline).await.unwrap();

    let ids = claim_ids_of(&node.fixture.backend.take_calls());
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0], ids[2], "the deadline reaper repeats its own claim");
    assert_ne!(ids[0], ids[1], "the dispatch reaper's claim is another");
}

#[tokio::test(start_paused = true)]
async fn a_reaper_that_stops_with_a_claim_it_could_not_read_releases_it() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture.backend.take_calls();

    node.through_one_pass(&node.reapers(), ExpiryKind::CallDeadline, SHORTEST_WAIT)
        .await;

    let calls = node.fixture.backend.take_calls();
    let ids = claim_ids_of(&calls);
    assert_eq!(ids.len(), 1, "one pass ran before the stop");
    let claim_id = ids[0].clone();
    assert_eq!(
        released_by(&calls),
        vec![(ExpiryKind::CallDeadline, claim_id)]
    );
    assert_eq!(
        node.claim(ExpiryKind::CallDeadline).await.len(),
        1,
        "another reaper claims the entry at once, with no claim ttl passing"
    );
}

#[tokio::test(start_paused = true)]
async fn a_reaper_that_stops_releases_the_entries_it_could_not_handle() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);
    node.fixture.backend.take_calls();

    node.through_one_pass(&node.reapers(), ExpiryKind::CallDeadline, SHORTEST_WAIT)
        .await;

    let calls = node.fixture.backend.take_calls();
    assert_eq!(
        released_by(&calls).len(),
        1,
        "the failed entry's claim is released"
    );
    assert_eq!(node.claim(ExpiryKind::CallDeadline).await.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reaper_that_stops_after_handling_everything_it_claimed_releases_nothing() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture.backend.take_calls();

    node.through_one_pass(&node.reapers(), ExpiryKind::CallDeadline, SHORTEST_WAIT)
        .await;

    let calls = node.fixture.backend.take_calls();
    assert_eq!(
        claim_ids_of(&calls).len(),
        1,
        "a pass ran, so the stop had its chance to release"
    );
    assert_eq!(released_by(&calls), Vec::new());
    assert_eq!(node.state(), Some(CallState::Completed));
}

#[tokio::test]
async fn a_claim_whose_repeat_is_lost_again_is_released_by_its_id_and_the_next_pass_claims_under_a_new_id()
 {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 2);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    let lost = reapers.pass(ExpiryKind::CallDeadline).await;
    let lost_again = reapers.pass(ExpiryKind::CallDeadline).await;
    let state_after_the_repeat = node.state();
    let fresh = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the next pass claims afresh");

    assert!(
        matches!(lost, Err(BackendError::Ambiguous { .. })),
        "{lost:?}"
    );
    assert!(
        matches!(lost_again, Err(BackendError::Ambiguous { .. })),
        "{lost_again:?}"
    );
    assert_eq!(state_after_the_repeat, Some(CallState::Admitted));
    let calls = node.fixture.backend.take_calls();
    let ids = claim_ids_of(&calls);
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0], ids[1], "the first repeat is the same claim");
    assert_ne!(ids[1], ids[2], "the claim is not repeated a second time");
    let first = ids[0].clone();
    assert_eq!(
        released_by(&calls),
        vec![(ExpiryKind::CallDeadline, first)],
        "exactly one release, of the claim that could not be read twice"
    );
    assert_eq!(
        fresh,
        ReaperPass {
            kind: ExpiryKind::CallDeadline,
            claimed: 1,
            deferred: 0,
            failed: 0,
        },
        "the release made the entry due and the new claim took it"
    );
    assert_eq!(node.state(), Some(CallState::Completed));
}

#[tokio::test]
async fn a_repeat_the_backend_never_received_keeps_the_unanswered_id_for_one_more_try() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    node.fixture.backend.fail(FailingMethod::ClaimExpired, 1);
    let refused = reapers.pass(ExpiryKind::CallDeadline).await;
    let repeated = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the third pass repeats the claim whose answer was lost");

    assert!(
        matches!(refused, Err(BackendError::NotExecuted { .. })),
        "{refused:?}"
    );
    assert_eq!(repeated.claimed, 1);
    let calls = node.fixture.backend.take_calls();
    let ids = claim_ids_of(&calls);
    assert_eq!(ids.len(), 3);
    assert_eq!((&ids[0], &ids[1]), (&ids[2], &ids[2]));
    assert_eq!(released_by(&calls), Vec::new());
    assert_eq!(node.state(), Some(CallState::Completed));
}

#[tokio::test]
async fn a_release_that_fails_leaves_the_entries_hidden_until_the_hold_ends_and_the_next_claim_is_not_a_repeat()
 {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 2);
    node.fixture.backend.fail(FailingMethod::ReleaseExpired, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    let hidden = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the next pass claims afresh");
    let state_while_hidden = node.state();
    node.advance(CLAIM_TTL);
    let after_the_hold = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the hold has ended");

    assert_eq!(hidden.claimed, 0, "the release was not applied");
    assert_eq!(state_while_hidden, Some(CallState::Admitted));
    assert_eq!(after_the_hold.claimed, 1);
    assert_eq!(node.state(), Some(CallState::Completed));
    let calls = node.fixture.backend.take_calls();
    let ids = claim_ids_of(&calls);
    assert_eq!(ids.len(), 4);
    assert_eq!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    assert_ne!(ids[2], ids[3]);
    assert_eq!(
        released_by(&calls).len(),
        1,
        "the release is not sent again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeat_answered_after_the_handling_window_of_its_first_claim_is_released_unhandled() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    node.local.pass_monotonic_only(HANDLING_WINDOW);
    let repeated = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the repeat is answered");
    let state_after_the_repeat = node.state();
    let fresh = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the next pass claims afresh");

    assert_eq!(
        repeated,
        ReaperPass {
            kind: ExpiryKind::CallDeadline,
            claimed: 1,
            deferred: 1,
            failed: 0,
        },
        "what is left of the hold does not cover the handling window"
    );
    assert_eq!(state_after_the_repeat, Some(CallState::Admitted));
    let calls = node.fixture.backend.take_calls();
    let ids = claim_ids_of(&calls);
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    let first = ids[0].clone();
    assert_eq!(
        released_by(&calls),
        vec![(ExpiryKind::CallDeadline, first)],
        "the repeat's entries are released at once, by the id"
    );
    assert_eq!(fresh.claimed, 1);
    assert_eq!(node.state(), Some(CallState::Completed));
}

#[tokio::test]
async fn a_repeat_whose_entry_is_not_handled_is_released_by_its_id_when_the_reaper_stops() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    let repeated = reapers
        .pass(ExpiryKind::CallDeadline)
        .await
        .expect("the repeat is answered");
    reapers
        .run_until(ExpiryKind::CallDeadline, std::future::ready(()))
        .await;

    assert_eq!((repeated.claimed, repeated.failed), (1, 1));
    let calls = node.fixture.backend.take_calls();
    let first = claim_ids_of(&calls)[0].clone();
    assert_eq!(
        released_by(&calls),
        vec![(ExpiryKind::CallDeadline, first)],
        "the stop releases the repeated claim under the id of the first send"
    );
    assert_eq!(node.claim(ExpiryKind::CallDeadline).await.len(), 1);
}

#[tokio::test]
async fn a_release_that_fails_when_the_reaper_stops_leaves_the_entries_to_the_hold() {
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    node.fixture
        .backend
        .fail(FailingMethod::ClaimExpiredAnswerLost, 1);
    node.fixture.backend.fail(FailingMethod::ReleaseExpired, 1);
    node.fixture.backend.take_calls();
    let reapers = node.reapers();

    reapers.pass(ExpiryKind::CallDeadline).await.unwrap_err();
    reapers
        .run_until(ExpiryKind::CallDeadline, std::future::ready(()))
        .await;
    let hidden = node.claim(ExpiryKind::CallDeadline).await;
    node.advance(CLAIM_TTL);
    let after_the_hold = node.claim(ExpiryKind::CallDeadline).await;

    assert_eq!(released_by(&node.fixture.backend.take_calls()).len(), 1);
    assert_eq!(hidden, Vec::new(), "the failed release freed nothing");
    assert_eq!(after_the_hold.len(), 1, "the hold's end brings it back");
}

#[test]
fn reapers_can_be_shared_between_the_tasks_of_a_runtime() {
    fn shared<T: Send + Sync>() {}

    shared::<Reapers<'static>>();
}

/// Whether `future` panicked when it was polled.
async fn panicked<T>(future: impl Future<Output = T>) -> bool {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Ok(std::task::Poll::Ready(_)) => std::task::Poll::Ready(false),
            Err(_) => std::task::Poll::Ready(true),
        }
    })
    .await
}

#[tokio::test]
async fn a_pass_that_panics_after_its_claim_releases_nothing_and_leaves_the_entries_hidden_from_the_next_pass()
 {
    let kind = ExpiryKind::CallDeadline;
    let node = Node::admitted(CallSettings::default()).await;
    node.advance(PAST_THE_DEADLINE);
    let Node { fixture, clock, .. } = node;
    let faulty = FaultyBackend::new(fixture.backend);
    faulty.faults().panic_after_claim_of(kind, 1);
    let reapers = Reapers::new(
        &faulty,
        Dispatcher::new(
            &faulty,
            &clock,
            asking_node(),
            &housekeeping(),
            first_group(),
        ),
        &housekeeping(),
        shortest(),
    );
    faulty.inner().take_calls();

    assert!(panicked(reapers.pass(kind)).await);
    let after_the_panic = faulty.inner().take_calls();
    reapers.run_until(kind, std::future::ready(())).await;
    let after_the_stop = faulty.inner().take_calls();
    let next = reapers
        .pass(kind)
        .await
        .expect("the next pass claims what is due");
    let next_calls = faulty.inner().take_calls();

    assert_eq!(claim_ids_of(&after_the_panic).len(), 1);
    assert_eq!(released_by(&after_the_panic), Vec::new());
    assert_eq!(
        released_by(&after_the_stop),
        Vec::new(),
        "a stop releases what a pass held, and the pass that panicked held nothing the reaper knew of"
    );
    assert_eq!(
        next,
        ReaperPass {
            kind,
            claimed: 0,
            deferred: 0,
            failed: 0,
        },
        "the entries are hidden for the claim ttl"
    );
    assert_ne!(
        claim_ids_of(&next_calls),
        claim_ids_of(&after_the_panic),
        "the next pass claims under an id of its own, not the id of the claim that panicked"
    );
}
