use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    AttemptResult, Completion, ExpiryKind, ExpirySubject, Next, Resolve, ResolveReason,
    ResolveTarget, Transition,
};
use ostrel_backend::{Backend as _, BackendError, ManualClock};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, Ts};
use ostrel_proto::ostrel::RetryOn;
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use super::RetryArmingBackend;
use crate::dispatch::retry_timers::{ArmedRetry, RetryTimerQueue, retry_timers};
use crate::test_backend::{CompleteReply, FakeBackend, TransitionReply};
use crate::test_support::{CallFixture, CallSettings, retrying};

const LONG: CallSettings = CallSettings {
    timeout: Duration::from_secs(120),
    stop_grace: None,
    result_retention: Duration::from_secs(3600),
};

/// The fake Backend the decorator wraps, with the call of the fixture it was built for.
struct World {
    backend: &'static FakeBackend,
    clock: Arc<ManualClock>,
    call_id: CallId,
    attempt: AttemptRef,
    armed_by: RetryArmingBackend,
    queue: RetryTimerQueue,
}

impl World {
    fn of(fixture: CallFixture) -> Self {
        let CallFixture {
            backend,
            clock,
            call_id,
            attempt,
            ..
        } = fixture;
        let backend: &'static FakeBackend = Box::leak(Box::new(backend));
        let (timers, queue) = retry_timers();
        Self {
            backend,
            clock,
            call_id,
            attempt,
            armed_by: RetryArmingBackend::new(backend, timers),
            queue,
        }
    }

    async fn admitted() -> Self {
        Self::of(CallFixture::admitted_with(LONG, retrying(3, &[RetryOn::NoResponders])).await)
    }

    async fn running() -> Self {
        Self::of(CallFixture::running_with(LONG, retrying(3, &[RetryOn::ResponderFailed])).await)
    }

    fn one_second_ahead(&self) -> Ts {
        use ostrel_backend::Clock as _;
        Ts::try_from(self.clock.now().unix_micros() + 1_000_000).expect("the test instant is valid")
    }

    fn retry_entry(&self) -> Option<Ts> {
        self.backend
            .expiry_entry(
                ExpiryKind::RetryDue,
                &ExpirySubject::Branch {
                    call_id: self.call_id,
                    branch: Branch::Unicast,
                },
            )
            .map(|(_, at)| at)
    }

    fn unclaimed_attempt_fails(&self, next: Next) -> Resolve {
        Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::NoResponders.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Unclaimed {
                call_id: self.call_id,
                attempt: AttemptNumber::FIRST,
            },
            next,
        }
    }
}

fn failed_result() -> AttemptResult {
    AttemptResult::Failed {
        detail: "the handler died".to_owned(),
        detail_code: String::new(),
    }
}

#[tokio::test]
async fn a_retry_a_resolution_scheduled_and_the_backend_applied_arms_its_timer() {
    let mut world = World::admitted().await;
    let retry_at = world.one_second_ahead();

    let transition = world
        .armed_by
        .resolve(world.unclaimed_attempt_fails(Next::RetryAt(retry_at)))
        .await
        .expect("the Backend answers");

    assert!(
        matches!(transition, Transition::Applied(_)),
        "{transition:?}"
    );
    assert_eq!(world.retry_entry(), Some(retry_at));
    assert_eq!(
        world.queue.armed_so_far(),
        vec![ArmedRetry {
            call_id: world.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2)
                .expect("the retry of the first attempt is the second"),
            at: retry_at,
        }]
    );
}

#[tokio::test]
async fn a_resolution_the_backend_found_stale_arms_nothing() {
    let mut world = World::admitted().await;
    world.backend.script_resolves([TransitionReply::Stale]);
    let retry_at = world.one_second_ahead();

    let transition = world
        .armed_by
        .resolve(world.unclaimed_attempt_fails(Next::RetryAt(retry_at)))
        .await
        .expect("the Backend answers");

    assert_eq!(transition, Transition::Stale);
    assert_eq!(world.queue.armed_so_far(), Vec::new());
}

#[tokio::test]
async fn a_resolution_that_failed_arms_nothing_and_fails_as_the_backend_did() {
    let mut world = World::admitted().await;
    world
        .backend
        .script_resolves([TransitionReply::NotExecuted]);
    let retry_at = world.one_second_ahead();

    let failed = world
        .armed_by
        .resolve(world.unclaimed_attempt_fails(Next::RetryAt(retry_at)))
        .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(world.queue.armed_so_far(), Vec::new());
}

#[tokio::test]
async fn a_resolution_that_ends_the_call_arms_nothing() {
    let mut world = World::admitted().await;

    world
        .armed_by
        .resolve(world.unclaimed_attempt_fails(Next::Final))
        .await
        .expect("the Backend answers");

    assert_eq!(world.queue.armed_so_far(), Vec::new());
}

#[tokio::test]
async fn a_result_the_backend_accepted_with_a_retry_arms_the_timer_of_its_branch() {
    let mut world = World::running().await;
    let retry_at = world.one_second_ahead();

    let completion = world
        .armed_by
        .complete(&world.attempt, failed_result(), Next::RetryAt(retry_at))
        .await
        .expect("the Backend accepts the result");

    assert!(
        matches!(completion, Completion::Accepted { .. }),
        "{completion:?}"
    );
    assert_eq!(
        world.queue.armed_so_far(),
        vec![ArmedRetry {
            call_id: world.call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::try_from(2)
                .expect("the retry of the first attempt is the second"),
            at: retry_at,
        }]
    );
}

#[tokio::test]
async fn a_result_sent_again_arms_no_second_timer() {
    let mut world = World::running().await;
    let retry_at = world.one_second_ahead();
    world
        .armed_by
        .complete(&world.attempt, failed_result(), Next::RetryAt(retry_at))
        .await
        .expect("the Backend accepts the result");
    assert_eq!(
        world.queue.armed_so_far().len(),
        1,
        "the first one armed its timer"
    );

    let replay = world
        .armed_by
        .complete(&world.attempt, failed_result(), Next::RetryAt(retry_at))
        .await
        .expect("the Backend replays its answer");

    assert!(matches!(replay, Completion::Accepted { .. }), "{replay:?}");
    assert_eq!(world.queue.armed_so_far(), Vec::new());
}

#[tokio::test]
async fn a_result_the_backend_refused_arms_nothing() {
    let mut world = World::running().await;
    let retry_at = world.one_second_ahead();
    world
        .backend
        .script_completes([CompleteReply::Answer(Box::new(
            Completion::AlreadyCompleted,
        ))]);

    let completion = world
        .armed_by
        .complete(&world.attempt, failed_result(), Next::RetryAt(retry_at))
        .await
        .expect("the Backend answers");

    assert_eq!(completion, Completion::AlreadyCompleted);
    assert_eq!(world.queue.armed_so_far(), Vec::new());
}

#[tokio::test]
async fn a_result_that_ends_its_call_arms_nothing() {
    let mut world = World::running().await;

    world
        .armed_by
        .complete(&world.attempt, failed_result(), Next::Final)
        .await
        .expect("the Backend accepts the result");

    assert_eq!(world.queue.armed_so_far(), Vec::new());
}

#[tokio::test]
async fn every_other_call_passes_through_to_the_wrapped_backend() {
    let world = World::admitted().await;

    let through = world
        .armed_by
        .call(&world.call_id)
        .await
        .expect("the read passes through")
        .map(|record| record.state);
    let direct = world
        .backend
        .call(&world.call_id)
        .await
        .expect("the read is answered")
        .map(|record| record.state);

    assert_eq!(through, direct);
    assert!(through.is_some(), "the call exists");
}
