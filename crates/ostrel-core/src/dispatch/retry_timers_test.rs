use std::future::Future;
use std::time::Duration;

use ostrel_backend::types::{
    CallMove, CallState, Completion, ExpiryKind, ExpirySubject, GroupInfo, LedTo, Made, Moved,
    Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Clock, ManualClock};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_gateway_proto::ostrel::RetryOn;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode};
use ostrel_values::Ts;
use std::sync::Arc;

use super::*;
use crate::dispatch::DispatchableCall;
use crate::dispatch::mod_test::{first, group, housekeeping};
use crate::node_clock::NodeClock;
use crate::span_id_draw::SpanIdDraw;
use crate::test_backend::{FakeCall, TransitionReply};
use crate::test_support::{CallFixture, CallSettings, asking_node, retrying};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const YIELDS_BEFORE_GIVING_UP: usize = 10_000;

/// The real time after which a held read that was never entered fails the test instead of hanging it.
const GATE_GRACE: Duration = Duration::from_secs(30);

/// Waits until the read the gate holds was entered, and fails saying so when it never is.
async fn bounded_entry(gate: &crate::test_backend::AdmitGate) {
    tokio::time::timeout(GATE_GRACE, gate.entered())
        .await
        .expect("the held read was never entered");
}

const LONG: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

/// The instant at which the timer of a retry due at `due` wakes: the grace after it.
fn fires_at(due: Ts) -> Ts {
    at(due.unix_micros()
        + i64::try_from(RETRY_TIMER_GRACE.as_micros()).expect("the grace is a few microseconds"))
}

fn create() -> OpId {
    crate::test_support::op(CREATE)
}

fn eu(credits: u64) -> Vec<GroupInfo> {
    vec![group("eu", 1, credits)]
}

fn at(micros: i64) -> Ts {
    Ts::try_from(micros).expect("the test instant is valid")
}

fn attempt(call_id: CallId, branch: Branch, number: u32) -> AttemptRef {
    AttemptRef {
        call_id,
        branch,
        attempt: AttemptNumber::try_from(number).expect("the test attempt number is valid"),
    }
}

fn moved(made: Made) -> Moved {
    Moved {
        made,
        call: CallMove {
            sampled: false,
            trace_id: None,
            op: create(),
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: Ts::UNIX_EPOCH,
            left: CallState::Running,
            entered: CallState::Backoff,
            outcome: None,
            led_to: LedTo::Nothing,
        },
        attempts: Vec::new(),
    }
}

fn unavailable() -> Outcome {
    Outcome {
        code: OutcomeCode::NoResponders.into(),
        ..Outcome::default()
    }
}

fn resolution(target: ResolveTarget, next: Next) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: unavailable(),
        },
        target,
        next,
    }
}

fn some_call() -> CallId {
    CallId::generate()
}

fn eu_group() -> GroupName {
    "eu".parse().expect("the test group name is valid")
}

mod arming {
    use super::*;

    const RETRY_AT: i64 = 1_800_000_001_000_000;

    fn number(attempt: u32) -> AttemptNumber {
        AttemptNumber::try_from(attempt).expect("the test attempt number is valid")
    }

    fn retrying(made: Made, attempt: u32, due: i64) -> Moved {
        let mut moved = moved(made);
        moved.call.led_to = LedTo::Retry {
            outcome: unavailable(),
            attempt: number(attempt),
            at: at(due),
        };
        moved
    }

    #[test]
    fn a_resolution_that_led_to_a_retry_arms_the_unicast_branch_with_the_attempt_and_instant_the_backend_named()
     {
        for target in [
            ResolveTarget::Call(some_call()),
            ResolveTarget::Unclaimed {
                call_id: some_call(),
                attempt: AttemptNumber::FIRST,
            },
        ] {
            let call_id = match &target {
                ResolveTarget::Call(call_id) | ResolveTarget::Unclaimed { call_id, .. } => *call_id,
                ResolveTarget::Attempt(_) | ResolveTarget::Branch { .. } => unreachable!(),
            };
            let resolve = resolution(target, Next::RetryAt(at(RETRY_AT)));

            let armed = armed_by_resolve(
                &resolve,
                &Transition::Applied(retrying(Made::New, 4, RETRY_AT + 7)),
            );

            assert_eq!(
                armed,
                Some(ArmedRetry {
                    call_id,
                    branch: Branch::Unicast,
                    attempt: number(4),
                    at: at(RETRY_AT + 7),
                    trace: None,
                }),
                "the instant is the Backend's, not the one the resolution asked for"
            );
        }
    }

    #[test]
    fn a_resolution_of_a_broadcast_branch_or_attempt_arms_that_branch_and_no_other() {
        let call_id = some_call();
        let branch = Branch::Group(eu_group());
        for target in [
            ResolveTarget::Branch {
                call_id,
                branch: branch.clone(),
                attempt: AttemptNumber::FIRST,
            },
            ResolveTarget::Attempt(attempt(call_id, branch.clone(), 1)),
        ] {
            let resolve = resolution(target, Next::RetryAt(at(RETRY_AT)));

            let armed = armed_by_resolve(
                &resolve,
                &Transition::Applied(retrying(Made::New, 2, RETRY_AT)),
            );

            assert_eq!(
                armed,
                Some(ArmedRetry {
                    call_id,
                    branch: branch.clone(),
                    attempt: number(2),
                    at: at(RETRY_AT),
                    trace: None,
                })
            );
        }
    }

    #[test]
    fn a_resolution_the_backend_found_stale_arms_nothing() {
        let resolve = resolution(
            ResolveTarget::Call(some_call()),
            Next::RetryAt(at(RETRY_AT)),
        );

        assert_eq!(armed_by_resolve(&resolve, &Transition::Stale), None);
    }

    #[test]
    fn a_resolution_the_backend_applied_without_a_retry_arms_nothing_whatever_it_asked_for() {
        let resolve = resolution(
            ResolveTarget::Call(some_call()),
            Next::RetryAt(at(RETRY_AT)),
        );
        let redelivered = {
            let mut moved = moved(Made::New);
            moved.call.led_to = LedTo::Redelivery { group: eu_group() };
            moved
        };

        for answer in [moved(Made::New), redelivered] {
            assert_eq!(
                armed_by_resolve(&resolve, &Transition::Applied(answer.clone())),
                None,
                "{:?} schedules no retry",
                answer.call.led_to
            );
        }
    }

    #[test]
    fn a_replayed_resolution_arms_nothing() {
        let resolve = resolution(
            ResolveTarget::Call(some_call()),
            Next::RetryAt(at(RETRY_AT)),
        );

        assert_eq!(
            armed_by_resolve(
                &resolve,
                &Transition::Applied(retrying(Made::Replay, 2, RETRY_AT))
            ),
            None
        );
    }

    #[test]
    fn a_completion_that_led_to_a_retry_arms_the_branch_of_its_attempt() {
        let call_id = some_call();
        let branch = Branch::Group(eu_group());
        let ended = attempt(call_id, branch.clone(), 1);
        let completion = Completion::Accepted {
            is_final: false,
            moved: retrying(Made::New, 2, RETRY_AT),
        };

        assert_eq!(
            armed_by_completion(&ended, &completion),
            Some(ArmedRetry {
                call_id,
                branch,
                attempt: number(2),
                at: at(RETRY_AT),
                trace: None,
            })
        );
    }

    #[test]
    fn a_completion_that_is_a_replay_arms_nothing() {
        let ended = attempt(some_call(), Branch::Unicast, 1);
        let completion = Completion::Accepted {
            is_final: false,
            moved: retrying(Made::Replay, 2, RETRY_AT),
        };

        assert_eq!(armed_by_completion(&ended, &completion), None);
    }

    #[test]
    fn a_completion_the_backend_did_not_apply_arms_nothing() {
        let ended = attempt(some_call(), Branch::Unicast, 1);

        assert_eq!(
            armed_by_completion(&ended, &Completion::AlreadyCompleted),
            None
        );
        assert_eq!(armed_by_completion(&ended, &Completion::Gone), None);
    }

    #[test]
    fn a_completion_the_backend_accepted_without_a_retry_arms_nothing() {
        let ended = attempt(some_call(), Branch::Unicast, 1);
        let completion = Completion::Accepted {
            is_final: true,
            moved: moved(Made::New),
        };

        assert_eq!(armed_by_completion(&ended, &completion), None);
    }
}

/// A node on one clock that the test moves: the local clock and Backend time are the same instants.
struct Node {
    fixture: CallFixture,
    clock: NodeClock,
    local: Arc<ManualClock>,
}

impl Node {
    /// A node whose call ended its first attempt with `NO_RESPONDERS` and waits one second for its retry, with
    /// a group that can take the retry once it is due. The reaper of no node ran.
    async fn backing_off() -> Self {
        Self::backing_off_with(LONG).await
    }

    async fn backing_off_with(settings: CallSettings) -> Self {
        let fixture = CallFixture::admitted_with(
            settings,
            retrying(3, &[RetryOn::NoResponders, RetryOn::Overloaded]),
        )
        .await;
        fixture.backend.set_members(&create(), Vec::new());
        let local = Arc::clone(&fixture.clock);
        let clock = NodeClock::sync(Arc::clone(&local) as Arc<dyn Clock>, &fixture.backend)
            .await
            .expect("the fake Backend answers its time");
        let node = Self {
            fixture,
            clock,
            local,
        };
        let call = node.call().await;
        let ended = node
            .dispatcher()
            .dispatch(&call)
            .await
            .expect("the attempt ends");
        assert!(
            matches!(ended, Dispatched::Retried(_)),
            "the call waits for a retry, was {ended:?}"
        );
        node.fixture.backend.set_members(&create(), eu(4));
        node.fixture.backend.take_calls();
        node
    }

    fn dispatcher(&self) -> Dispatcher<'_> {
        Dispatcher::new(
            &self.fixture.backend,
            &self.clock,
            asking_node(),
            &housekeeping(),
            first(),
        )
        .drawing_span_ids_by(SpanIdDraw { below: &|_bound| 0 })
    }

    async fn call(&self) -> DispatchableCall {
        DispatchableCall::of_record(self.fixture.call_id, &self.fixture.record().await)
            .expect("the test call is dispatchable")
    }

    fn retry_entry(&self) -> Option<(ostrel_backend::types::ExpiryId, Ts)> {
        self.fixture.backend.expiry_entry(
            ExpiryKind::RetryDue,
            &ExpirySubject::Branch {
                call_id: self.fixture.call_id,
                branch: Branch::Unicast,
            },
        )
    }

    fn retry_at(&self) -> Ts {
        self.retry_entry().expect("a retry waits").1
    }

    fn armed(&self) -> ArmedRetry {
        ArmedRetry {
            call_id: self.fixture.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2)
                .expect("the retry of the first attempt is the second"),
            at: self.retry_at(),
            trace: None,
        }
    }

    fn state(&self) -> Option<CallState> {
        self.fixture.backend.state_of(&self.fixture.call_id)
    }

    fn advance_to(&self, to: Ts) {
        self.local
            .set(to)
            .expect("the test clock only moves forward");
    }

    fn dispatches(&self) -> usize {
        self.fixture
            .backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::Dispatch { .. }))
            .count()
    }

    /// Runs `scenario` while this node's timers run, and fails if they stop first.
    async fn timed<T>(&self, queue: RetryTimerQueue, scenario: impl Future<Output = T>) -> T {
        let dispatcher = self.dispatcher();
        tokio::select! {
            () = dispatcher.serve_retry_timers(queue) => panic!("the timers of a node never stop by themselves"),
            out = scenario => out,
        }
    }

    /// Waits, for a bounded number of turns, until the call is in `wanted`.
    async fn until_state(&self, wanted: CallState) -> bool {
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if self.state() == Some(wanted) {
                return true;
            }
            tokio::task::yield_now().await;
        }
        false
    }

    /// Waits, for a bounded number of turns, until `sleepers` timers wait for the clock to move.
    async fn until_sleeping(&self, sleepers: usize) -> bool {
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if self.local.sleepers() == sleepers {
                return true;
            }
            tokio::task::yield_now().await;
        }
        false
    }

    /// Sets the clocks to `now`, arms `retry` and runs the timers of this node until every timer has ended, which
    /// is the condition that the timer woke, read the call and did whatever it does. Bounded in real time.
    async fn served_at(&self, now: Ts, retry: ArmedRetry) {
        self.advance_to(now);
        let (timers, queue) = retry_timers();
        timers.arm(retry);
        drop(timers);
        tokio::time::timeout(GATE_GRACE, self.dispatcher().serve_retry_timers(queue))
            .await
            .expect("the timer ends once it has read the call and acted on it");
    }

    /// How many reads of the call and how many dispatches the Backend was asked for since the last look.
    fn reads_and_dispatches(&self) -> (usize, usize) {
        let calls = self.fixture.backend.take_calls();
        let reads = calls
            .iter()
            .filter(|call| matches!(call, FakeCall::Call { .. }))
            .count();
        let dispatches = calls
            .iter()
            .filter(|call| matches!(call, FakeCall::Dispatch { .. }))
            .count();
        (reads, dispatches)
    }
}

mod the_timer {
    use super::*;

    #[tokio::test]
    async fn dispatches_the_retry_when_the_clock_reaches_its_instant_plus_the_grace_and_not_before()
    {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();

        let before_and_after = node
            .timed(queue, async {
                timers.arm(node.armed());
                assert!(
                    node.until_sleeping(1).await,
                    "the timer sleeps for the instant"
                );
                node.advance_to(at(fires_at(due).unix_micros() - 1));
                assert!(
                    node.until_sleeping(1).await,
                    "a microsecond before the instant plus the grace the timer still sleeps"
                );
                let before = (node.state(), node.dispatches());
                node.advance_to(fires_at(due));
                assert!(
                    node.until_state(CallState::Queued).await,
                    "the timer dispatches the retry at its instant"
                );
                (before, node.dispatches())
            })
            .await;

        assert_eq!(
            before_and_after,
            ((Some(CallState::Backoff), 0), 1),
            "no dispatch before the instant, exactly one at it"
        );
    }

    #[tokio::test]
    async fn dispatches_nothing_while_the_clock_stands_still() {
        let node = Node::backing_off().await;
        let (timers, queue) = retry_timers();

        let state = node
            .timed(queue, async {
                timers.arm(node.armed());
                assert!(
                    node.until_sleeping(1).await,
                    "the timer sleeps for the instant"
                );
                (node.state(), node.dispatches())
            })
            .await;

        assert_eq!(state, (Some(CallState::Backoff), 0));
    }

    #[tokio::test]
    async fn a_retry_dispatched_by_the_timer_leaves_no_retry_entry_for_a_reaper() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();

        node.timed(queue, async {
            timers.arm(node.armed());
            assert!(
                node.until_sleeping(1).await,
                "the timer sleeps for the instant"
            );
            node.advance_to(fires_at(due));
            assert!(
                node.until_state(CallState::Queued).await,
                "the retry is dispatched"
            );
        })
        .await;

        assert_eq!(node.retry_entry(), None);
    }

    #[tokio::test]
    async fn does_nothing_for_a_call_that_ended_before_the_instant() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let mut record = node.fixture.record().await;
        record.state = CallState::Completed;
        for branch in &mut record.branches {
            branch.state = CallState::Completed;
        }
        node.fixture
            .backend
            .set_record(node.fixture.call_id, record);
        node.fixture.backend.take_calls();

        node.served_at(fires_at(due), node.armed()).await;

        assert_eq!(
            node.reads_and_dispatches(),
            (1, 0),
            "the timer read the call and dispatched nothing"
        );
    }

    #[tokio::test]
    async fn does_nothing_for_a_call_whose_record_is_gone() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        node.fixture.backend.lose_record(node.fixture.call_id);
        node.fixture.backend.take_calls();

        node.served_at(fires_at(due), node.armed()).await;

        assert_eq!(
            node.reads_and_dispatches(),
            (1, 0),
            "the timer read the call and dispatched nothing"
        );
    }

    #[tokio::test]
    async fn leaves_a_call_that_passed_its_deadline_before_the_instant_to_the_deadline_handling() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let deadline = node.fixture.deadline;
        node.fixture.backend.take_calls();

        node.served_at(deadline, node.armed()).await;

        assert!(deadline > due, "the deadline is after the retry's instant");
        assert_eq!(
            (
                node.state(),
                node.retry_entry().is_some(),
                node.reads_and_dispatches()
            ),
            (Some(CallState::Backoff), true, (1, 1)),
            "the timer asked for the dispatch, the Backend answered stale, and the call keeps backing off for the deadline's own handling"
        );
    }

    #[tokio::test]
    async fn dropping_the_timers_drops_every_sleeping_timer_without_dispatching_it() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();
        node.timed(queue, async {
            timers.arm(node.armed());
            assert!(
                node.until_sleeping(1).await,
                "the timer sleeps for the instant"
            );
        })
        .await;

        assert_eq!(
            node.local.sleepers(),
            0,
            "no timer sleeps once the timers stopped"
        );
        node.advance_to(fires_at(due));
        assert_eq!(node.dispatches(), 0, "a stopped node dispatches nothing");
        assert_eq!(node.state(), Some(CallState::Backoff));
    }

    #[tokio::test]
    async fn a_retry_dropped_with_its_node_is_dispatched_by_the_reaper_of_another() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();
        node.timed(queue, async {
            timers.arm(node.armed());
            assert!(
                node.until_sleeping(1).await,
                "the timer sleeps for the instant"
            );
        })
        .await;
        node.advance_to(fires_at(due));
        let (entry, _) = node.retry_entry().expect("the retry's entry stays");

        let dispatched = node
            .dispatcher()
            .retry_due(
                &entry,
                &crate::test_backend::unclaimed(),
                node.fixture.call_id,
                &Branch::Unicast,
            )
            .await
            .expect("another node's reaper dispatches it");

        assert!(
            matches!(dispatched, Dispatched::Queued { .. }),
            "{dispatched:?}"
        );
        assert_eq!(node.state(), Some(CallState::Queued));
    }

    #[tokio::test]
    async fn arming_the_same_retry_again_leaves_one_sleeping_timer_and_one_dispatch() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();

        let dispatches = node
            .timed(queue, async {
                timers.arm(node.armed());
                timers.arm(node.armed());
                timers.arm(node.armed());
                assert!(
                    node.until_sleeping(1).await,
                    "three arms of one branch leave one sleeping timer"
                );
                node.advance_to(fires_at(due));
                assert!(
                    node.until_state(CallState::Queued).await,
                    "the retry is dispatched"
                );
                node.dispatches()
            })
            .await;

        assert_eq!(dispatches, 1);
    }

    #[tokio::test]
    async fn arming_a_branch_for_a_later_instant_replaces_its_timer() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let later = ArmedRetry {
            at: at(due.unix_micros() + 1_000_000),
            ..node.armed()
        };
        let (timers, queue) = retry_timers();

        let (sleeping_past_the_first, dispatches_at_the_later) = node
            .timed(queue, async {
                timers.arm(node.armed());
                timers.arm(later.clone());
                assert!(
                    node.until_sleeping(1).await,
                    "two arms of one branch leave one sleeping timer"
                );
                node.advance_to(fires_at(due));
                let sleeping_past_the_first = node.until_sleeping(1).await;
                node.advance_to(fires_at(later.at));
                assert!(
                    node.until_state(CallState::Queued).await,
                    "the replacement dispatches the retry at its own instant"
                );
                (sleeping_past_the_first, node.dispatches())
            })
            .await;

        assert!(
            sleeping_past_the_first,
            "the first timer was replaced, so the instant it was armed for wakes nothing"
        );
        assert_eq!(dispatches_at_the_later, 1);
    }

    #[tokio::test]
    async fn times_the_retries_of_different_calls_apart() {
        let first_call = Node::backing_off().await;
        let second_branch = Branch::Group(eu_group());
        let due = first_call.retry_at();
        let (timers, queue) = retry_timers();

        let sleeping = first_call
            .timed(queue, async {
                timers.arm(first_call.armed());
                timers.arm(ArmedRetry {
                    call_id: first_call.fixture.call_id,
                    branch: second_branch,
                    attempt: AttemptNumber::FIRST,
                    at: at(due.unix_micros() + 1_000_000),
                    trace: None,
                });
                first_call.until_sleeping(2).await
            })
            .await;

        assert!(sleeping, "two branches are two timers");
    }

    #[tokio::test]
    async fn a_dispatch_that_fails_is_left_to_the_reaper_with_the_retry_entry_in_place() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        node.fixture
            .backend
            .script_dispatches([TransitionReply::NotExecuted]);
        node.fixture.backend.take_calls();

        node.served_at(fires_at(due), node.armed()).await;

        assert_eq!(
            (
                node.state(),
                node.retry_entry().is_some(),
                node.reads_and_dispatches()
            ),
            (Some(CallState::Backoff), true, (1, 1)),
            "one failed dispatch, no local retry loop, the entry for the reaper"
        );
    }
}

mod the_timer_of_a_retry_that_was_replaced {
    use super::*;

    #[tokio::test]
    async fn does_nothing_when_the_branch_backs_off_again_for_a_later_attempt() {
        does_nothing_for_the_later_backoff(Vec::new()).await;
    }

    #[tokio::test]
    async fn does_nothing_for_the_later_backoff_when_the_group_has_no_credit() {
        does_nothing_for_the_later_backoff(eu(0)).await;
    }

    async fn does_nothing_for_the_later_backoff(members: Vec<GroupInfo>) {
        let node = Node::backing_off().await;
        let stale = node.armed();
        node.fixture.backend.set_members(&create(), members);
        node.advance_to(fires_at(stale.at));
        let call = node.call().await;
        let again = node
            .dispatcher()
            .dispatch(&call)
            .await
            .expect("the reaper's dispatch finds no group and ends the attempt");
        assert!(
            matches!(again, Dispatched::Retried(_)),
            "the call backs off for its third attempt, was {again:?}"
        );
        node.fixture.backend.take_calls();
        let (timers, queue) = retry_timers();

        timers.arm(stale);
        drop(timers);
        tokio::time::timeout(GATE_GRACE, node.dispatcher().serve_retry_timers(queue))
            .await
            .expect("the timer of the replaced retry ends once it has read the call");

        let calls: Vec<String> = node
            .fixture
            .backend
            .take_calls()
            .iter()
            .map(|call| format!("{call:?}"))
            .collect();
        let sent: Vec<&String> = calls
            .iter()
            .filter(|call| call.starts_with("Dispatch") || call.starts_with("Resolve"))
            .collect();
        assert_eq!(
            (node.state(), sent),
            (Some(CallState::Backoff), Vec::<&String>::new()),
            "a timer of the second attempt's retry sends nothing for the third, whose backoff is not due"
        );
    }
}

mod racing_the_reaper {
    use super::*;

    #[tokio::test]
    async fn a_timer_whose_read_was_held_while_a_reaper_dispatched_the_retry_is_a_no_op() {
        let node = Node::backing_off().await;
        node.advance_to(node.retry_at());
        let (entry, _) = node.retry_entry().expect("a retry waits");
        let gate = node.fixture.backend.hold_next_call_read();
        let this_node = node.dispatcher();
        let armed = node.armed();
        let timer = this_node.retry_timer_due(&armed);
        let reaper = async {
            bounded_entry(&gate).await;
            let outcome = this_node
                .retry_due(
                    &entry,
                    &crate::test_backend::unclaimed(),
                    node.fixture.call_id,
                    &Branch::Unicast,
                )
                .await
                .expect("the reaper dispatches");
            gate.release();
            outcome
        };

        let (timer, reaper) = tokio::join!(timer, reaper);

        let timer = timer.expect("the timer finds the retry dispatched");
        assert!(matches!(reaper, Dispatched::Queued { .. }), "{reaper:?}");
        assert_eq!(timer, Dispatched::Stale);
        assert_eq!(node.state(), Some(CallState::Queued));
    }

    #[tokio::test]
    async fn a_reaper_whose_read_was_held_while_the_timer_dispatched_the_retry_is_a_no_op() {
        let node = Node::backing_off().await;
        node.advance_to(node.retry_at());
        let (entry, _) = node.retry_entry().expect("a retry waits");
        let gate = node.fixture.backend.hold_next_call_read();
        let this_node = node.dispatcher();
        let claim = crate::test_backend::unclaimed();
        let reaper = this_node.retry_due(&entry, &claim, node.fixture.call_id, &Branch::Unicast);
        let timer = async {
            bounded_entry(&gate).await;
            let outcome = this_node
                .retry_timer_due(&node.armed())
                .await
                .expect("the timer dispatches");
            gate.release();
            outcome
        };

        let (reaper, timer) = tokio::join!(reaper, timer);

        let reaper = reaper.expect("the reaper finds the retry dispatched");
        assert!(matches!(timer, Dispatched::Queued { .. }), "{timer:?}");
        assert_eq!(reaper, Dispatched::Stale);
        assert_eq!(node.state(), Some(CallState::Queued));
    }

    #[tokio::test]
    async fn two_timers_of_two_nodes_dispatch_the_retry_once() {
        let node = Node::backing_off().await;
        node.advance_to(node.retry_at());
        let gate = node.fixture.backend.hold_next_call_read();
        let this_node = node.dispatcher();
        let other_node = node.dispatcher();
        let armed = node.armed();
        let slow = this_node.retry_timer_due(&armed);
        let quick = async {
            bounded_entry(&gate).await;
            let outcome = other_node
                .retry_timer_due(&node.armed())
                .await
                .expect("the first timer dispatches");
            gate.release();
            outcome
        };

        let (slow, quick) = tokio::join!(slow, quick);

        assert!(matches!(quick, Dispatched::Queued { .. }), "{quick:?}");
        assert_eq!(
            slow.expect("the second finds it dispatched"),
            Dispatched::Stale
        );
    }
}

mod the_due_retry {
    use super::*;

    #[tokio::test]
    async fn a_retry_that_is_not_due_yet_is_not_dispatched_by_the_backend() {
        let node = Node::backing_off().await;
        let before = at(node.retry_at().unix_micros() - 1);
        node.advance_to(before);

        let dispatched = node
            .dispatcher()
            .retry_timer_due(&node.armed())
            .await
            .expect("the Backend answers stale");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(node.state(), Some(CallState::Backoff));
    }

    async fn not_due_yet_and_nobody_can_take_it(members: Vec<GroupInfo>) {
        let node = Node::backing_off().await;
        node.fixture.backend.set_members(&create(), members);
        let before = at(node.retry_at().unix_micros() - 1);
        node.advance_to(before);
        node.fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .retry_timer_due(&node.armed())
            .await
            .expect("the Backend answers stale");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            (node.state(), node.retry_entry().map(|(_, due)| due)),
            (Some(CallState::Backoff), Some(node.retry_at())),
            "the attempt that waits for its backoff is not ended early"
        );
    }

    #[tokio::test]
    async fn a_retry_that_is_not_due_is_not_ended_for_want_of_a_group() {
        not_due_yet_and_nobody_can_take_it(Vec::new()).await;
    }

    #[tokio::test]
    async fn a_retry_that_is_not_due_is_not_ended_for_want_of_credit() {
        not_due_yet_and_nobody_can_take_it(eu(0)).await;
    }

    #[tokio::test]
    async fn a_call_that_is_not_backing_off_is_not_dispatched_and_its_entry_is_left_alone() {
        let node = Node::backing_off().await;
        node.advance_to(node.retry_at());
        let mut record = node.fixture.record().await;
        record.state = CallState::Running;
        for branch in &mut record.branches {
            branch.state = CallState::Running;
        }
        node.fixture
            .backend
            .set_record(node.fixture.call_id, record);
        node.fixture.backend.take_calls();

        let dispatched = node
            .dispatcher()
            .retry_timer_due(&node.armed())
            .await
            .expect("the timer finds the call moved on");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(
            node.fixture.backend.take_calls(),
            vec![FakeCall::Call {
                call_id: node.fixture.call_id
            }],
            "one read, and nothing acknowledged or dispatched"
        );
    }

    #[tokio::test]
    async fn a_failed_dispatch_is_an_error_the_caller_sees() {
        let node = Node::backing_off().await;
        node.advance_to(node.retry_at());
        node.fixture
            .backend
            .script_dispatches([TransitionReply::NotExecuted]);

        let failed = node.dispatcher().retry_timer_due(&node.armed()).await;

        assert!(
            matches!(failed, Err(DispatchError::Backend(_))),
            "{failed:?}"
        );
        assert_eq!(node.state(), Some(CallState::Backoff));
    }
}

mod arming_by_a_dispatch {
    use super::*;

    async fn unanswered_and_retrying() -> (CallFixture, NodeClock) {
        let fixture = CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let clock = NodeClock::sync(
            Arc::clone(&fixture.clock) as Arc<dyn Clock>,
            &fixture.backend,
        )
        .await
        .expect("the fake Backend answers its time");
        (fixture, clock)
    }

    async fn dispatch_on(
        fixture: &CallFixture,
        clock: &NodeClock,
        retries: RetryTimers,
    ) -> Result<Dispatched, DispatchError> {
        let call = DispatchableCall::of_record(fixture.call_id, &fixture.record().await)
            .expect("the test call is dispatchable");
        Dispatcher::new(
            &fixture.backend,
            clock,
            asking_node(),
            &housekeeping(),
            first(),
        )
        .drawing_span_ids_by(SpanIdDraw { below: &|_bound| 0 })
        .arming_retries_on(retries)
        .dispatch(&call)
        .await
    }

    #[tokio::test]
    async fn a_call_that_finds_no_group_and_retries_arms_the_timer_of_its_retry() {
        let (fixture, clock) = unanswered_and_retrying().await;
        let retry_at = at(fixture.clock.now().unix_micros() + 1_000_000);
        let (timers, mut queue) = retry_timers();

        let dispatched = dispatch_on(&fixture, &clock, timers)
            .await
            .expect("the attempt ends");

        assert!(
            matches!(dispatched, Dispatched::Retried(_)),
            "{dispatched:?}"
        );
        let trace =
            crate::test_support::trace_of_the_sample_call(&fixture.backend, fixture.call_id).await;
        assert_eq!(
            queue.armed_so_far(),
            vec![ArmedRetry {
                call_id: fixture.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::try_from(2)
                    .expect("the retry of the first attempt is the second"),
                at: retry_at,
                trace: Some(trace),
            }]
        );
    }

    #[tokio::test]
    async fn an_end_the_backend_found_stale_arms_nothing() {
        let (fixture, clock) = unanswered_and_retrying().await;
        fixture.backend.script_resolves([TransitionReply::Stale]);
        let (timers, mut queue) = retry_timers();

        let dispatched = dispatch_on(&fixture, &clock, timers)
            .await
            .expect("the attempt is handled");

        assert_eq!(dispatched, Dispatched::Stale);
        assert_eq!(queue.armed_so_far(), Vec::new());
    }

    #[tokio::test]
    async fn an_end_that_never_executed_arms_nothing() {
        let (fixture, clock) = unanswered_and_retrying().await;
        fixture
            .backend
            .script_resolves([TransitionReply::NotExecuted]);
        let (timers, mut queue) = retry_timers();

        let failed = dispatch_on(&fixture, &clock, timers).await;

        assert!(failed.is_err(), "{failed:?}");
        assert_eq!(queue.armed_so_far(), Vec::new());
    }

    #[tokio::test]
    async fn a_failure_the_policy_does_not_retry_arms_nothing() {
        let fixture =
            CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::ResponderFailed])).await;
        fixture.backend.set_members(&create(), Vec::new());
        let clock = NodeClock::sync(
            Arc::clone(&fixture.clock) as Arc<dyn Clock>,
            &fixture.backend,
        )
        .await
        .expect("the fake Backend answers its time");
        let (timers, mut queue) = retry_timers();

        let dispatched = dispatch_on(&fixture, &clock, timers)
            .await
            .expect("the attempt ends");

        assert!(
            matches!(dispatched, Dispatched::Failed(_)),
            "{dispatched:?}"
        );
        assert_eq!(queue.armed_so_far(), Vec::new());
    }
}

#[cfg(feature = "test-clock")]
mod announced {
    use super::*;
    use crate::armed_waits::{Armed, RETRY_TIMER_KIND, Waits};

    fn instances_of(node: &Node) -> Vec<Armed> {
        let label = format!(
            "{RETRY_TIMER_KIND}:{}/{}",
            node.fixture.call_id,
            Branch::Unicast
        );
        Waits::process()
            .snapshot()
            .into_iter()
            .filter(|(slot, _armed)| slot.label == label)
            .map(|(_slot, armed)| armed)
            .collect()
    }

    /// Yields until the timers of the call are exactly `wanted`, and fails with what they were when they never
    /// are.
    async fn until_instances(node: &Node, wanted: &[Armed]) {
        for _ in 0..YIELDS_BEFORE_GIVING_UP {
            if instances_of(node) == wanted {
                return;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(
            instances_of(node),
            wanted,
            "the timers announced never became what the scenario waited for"
        );
    }

    fn one(armed: Armed) -> Vec<Armed> {
        vec![armed]
    }

    #[tokio::test]
    async fn a_timer_waiting_for_its_instant_is_announced_asleep_under_the_label_of_its_call_and_branch()
     {
        let node = Node::backing_off().await;
        let (timers, queue) = retry_timers();

        node.timed(queue, async {
            timers.arm(node.armed());
            until_instances(
                &node,
                &one(Armed {
                    generation: 1,
                    asleep: true,
                }),
            )
            .await;
        })
        .await;
    }

    #[tokio::test]
    async fn a_timer_that_fired_leaves_no_entry_behind() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();

        node.timed(queue, async {
            timers.arm(node.armed());
            until_instances(
                &node,
                &one(Armed {
                    generation: 1,
                    asleep: true,
                }),
            )
            .await;
            node.advance_to(fires_at(due));
            assert!(node.until_state(CallState::Queued).await);
            until_instances(&node, &[]).await;
        })
        .await;
    }

    #[tokio::test]
    async fn a_branch_armed_again_and_fired_leaves_no_entry_of_either_of_its_timers() {
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let (timers, queue) = retry_timers();

        node.timed(queue, async {
            timers.arm(node.armed());
            until_instances(
                &node,
                &one(Armed {
                    generation: 1,
                    asleep: true,
                }),
            )
            .await;
            timers.arm(node.armed());
            node.advance_to(fires_at(due));
            assert!(node.until_state(CallState::Queued).await);
            until_instances(&node, &[]).await;
        })
        .await;
    }

    #[tokio::test]
    async fn a_node_that_stops_its_timers_leaves_no_entry_of_a_timer_that_still_slept() {
        let node = Node::backing_off().await;
        let (timers, queue) = retry_timers();

        let live = node
            .timed(queue, async {
                timers.arm(node.armed());
                until_instances(
                    &node,
                    &one(Armed {
                        generation: 1,
                        asleep: true,
                    }),
                )
                .await;
                instances_of(&node).len()
            })
            .await;

        assert_eq!(
            (live, instances_of(&node)),
            (1, Vec::new()),
            "one timer slept while the node served, and none is announced once it stopped"
        );
    }
}

mod the_lines_of_a_timer {
    use super::*;
    use crate::test_support::{logging, trace_of_the_sample_call};

    async fn in_its_trace(node: &Node) -> ArmedRetry {
        ArmedRetry {
            trace: Some(
                trace_of_the_sample_call(&node.fixture.backend, node.fixture.call_id).await,
            ),
            ..node.armed()
        }
    }

    fn assert_in_the_trace_and_span_of_the_call(line: &str, node: &Node, span: &str) {
        for expected in [
            format!("trace_id={}", crate::test_support::CALL_TRACE_ID),
            format!("span_id={span}"),
            format!("call_id={}", node.fixture.call_id),
        ] {
            assert!(line.contains(&expected), "{expected} is not in {line}");
        }
    }

    async fn the_span_of_the_call(node: &Node) -> String {
        node.fixture.record().await.span_id.to_string()
    }

    #[tokio::test]
    async fn the_line_of_a_timer_that_fired_is_in_the_trace_and_span_of_its_call() {
        let (logs, _guard) = logging();
        let node = Node::backing_off().await;
        let due = node.retry_at();
        let retry = in_its_trace(&node).await;

        node.served_at(fires_at(due), retry).await;

        let lines = logs.lines_with("a retry timer fired");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_in_the_trace_and_span_of_the_call(
            &lines[0],
            &node,
            &the_span_of_the_call(&node).await,
        );
    }

    #[tokio::test]
    async fn the_line_of_a_timer_that_could_not_dispatch_is_in_the_trace_and_span_of_its_call() {
        let (logs, _guard) = logging();
        let node = Node::backing_off().await;
        let due = node.retry_at();
        node.fixture
            .backend
            .script_dispatches([TransitionReply::NotExecuted]);
        let retry = in_its_trace(&node).await;

        node.served_at(fires_at(due), retry).await;

        let lines = logs.lines_with("a retry timer could not dispatch its retry");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_in_the_trace_and_span_of_the_call(
            &lines[0],
            &node,
            &the_span_of_the_call(&node).await,
        );
    }

    #[tokio::test]
    async fn the_line_of_a_timer_of_a_call_in_no_trace_has_neither_trace_id_nor_span_id() {
        let (logs, _guard) = logging();
        let node = Node::backing_off().await;
        let due = node.retry_at();
        node.fixture
            .backend
            .script_dispatches([TransitionReply::NotExecuted]);

        node.served_at(fires_at(due), node.armed()).await;

        let lines = logs.lines_with("a retry timer could not dispatch its retry");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(!lines[0].contains("trace_id"), "{}", lines[0]);
        assert!(!lines[0].contains("span_id"), "{}", lines[0]);
    }
}
