//! What a move says whose it was: the op, exchange pattern and admission time of its call and the op and group
//! of each attempt it names, so that an observer counts a transition from its answer without reading the call
//! back. Every scenario admits at a time other than the start and uses an op, an exchange pattern and a group no
//! other conformance test does, so a Backend that answers a constant fails.

use std::time::Duration;

use ostrel_proto::identifiers::{AttemptRef, GroupName, NodeId, OpId, Ts};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};

use super::broadcast::broadcast_to;
use super::retrying::{by_id, cancel_request};
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, dispatch_to, group, later, new_call, op, registration,
    session, unicast_attempt,
};
use super::scenarios::{decided, ok_result};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{
    AttemptPhase, AttemptResult, CancelResult, CollectRule, Completion, Moved, NewCall, Next,
    Registration, Resolve, ResolveReason, ResolveTarget, Transition,
};

const ADMITTED_AFTER: Duration = Duration::from_secs(7);
const QUEUE_FOR: Duration = Duration::from_secs(5);
const WAIT_FOR: Duration = Duration::from_secs(10);

/// Moves the injected clock forward by an amount no earlier step moved it by, before each transition, so that a
/// Backend that names the time of the transition in place of the time of admission is told apart at every step.
struct Passing {
    steps: u64,
}

impl Passing {
    fn new() -> Self {
        Self { steps: 0 }
    }

    async fn on<B: Backend>(
        &mut self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<(), ConformanceError> {
        self.steps += 1;
        let step = Duration::from_millis(100 * self.steps);
        fixture
            .clock()
            .set(later(fixture.backend().now().await?, step))?;
        Ok(())
    }
}

/// What every move of one call must name.
struct Whose {
    op: OpId,
    exchange_pattern: ExchangePattern,
    admitted_at: Ts,
    group: GroupName,
}

impl Whose {
    /// Asserts that `moved` names this call and, in each of its `attempts`, an attempt of this call in this group.
    fn is_named_by(&self, what: &str, moved: &Moved, attempts: usize) {
        assert_eq!(
            (
                &moved.call.op,
                moved.call.exchange_pattern,
                moved.call.admitted_at
            ),
            (&self.op, self.exchange_pattern, self.admitted_at),
            "{what}: the call"
        );
        assert_eq!(
            moved.attempts.len(),
            attempts,
            "{what}: the attempts it names"
        );
        for attempt in &moved.attempts {
            assert_eq!(
                (&attempt.op, &attempt.group),
                (&self.op, &self.group),
                "{what}: an attempt"
            );
        }
    }
}

fn applied(transition: Transition) -> Result<Moved, ConformanceError> {
    match transition {
        Transition::Applied(moved) => Ok(moved),
        Transition::Stale => Err(ConformanceError::Setup {
            what: "the transition applies",
        }),
    }
}

fn accepted(completion: Completion) -> Result<Moved, ConformanceError> {
    match completion {
        Completion::Accepted { moved, .. } => Ok(moved),
        Completion::AlreadyCompleted | Completion::Gone => Err(ConformanceError::Setup {
            what: "the result is accepted",
        }),
    }
}

fn moved_by_cancel(result: CancelResult) -> Result<Moved, ConformanceError> {
    match result {
        CancelResult::Stopping { moved, .. } | CancelResult::Finished { moved, .. } => Ok(moved),
        CancelResult::NotFound => Err(ConformanceError::Setup {
            what: "the cancel finds the call",
        }),
    }
}

fn invoices() -> OpId {
    op("acme.billing.v1.Invoices/Issue")
}

const BILLING: &str = "billing-eu";

/// A call of [`invoices`] with the exchange pattern `pattern`, admitted at a time after the start.
async fn admitted<B: Backend>(
    fixture: &ConformanceFixture<B>,
    pattern: ExchangePattern,
    broadcast: bool,
) -> Result<(NewCall, Whose), ConformanceError> {
    let admitted_at = later(conformance_start(), ADMITTED_AFTER);
    fixture.clock().set(admitted_at)?;
    let mut call = new_call(&invoices(), admitted_at);
    call.record.exchange_pattern = pattern.into();
    if broadcast && let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    fixture.backend().admit(call.clone()).await?;
    let whose = Whose {
        op: invoices(),
        exchange_pattern: pattern,
        admitted_at,
        group: group(BILLING),
    };
    Ok((call, whose))
}

async fn responder_in<B: Backend>(
    backend: &FaultyBackend<B>,
    name: &str,
    group_name: &str,
) -> Result<Registration, ConformanceError> {
    let responder = registration(
        &session(&format!("{name}-session")),
        NodeId::generate(),
        &group(group_name),
        &[invoices()],
    );
    backend.register(responder.clone()).await?;
    Ok(responder)
}

/// Admits a call, queues it in [`BILLING`] and has a responder claim its first attempt.
async fn running<B: Backend>(
    fixture: &ConformanceFixture<B>,
    pattern: ExchangePattern,
) -> Result<(NewCall, Whose, AttemptRef), ConformanceError> {
    let backend = fixture.backend();
    let (call, whose) = admitted(fixture, pattern, false).await?;
    let responder = responder_in(backend, "billing", BILLING).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(BILLING), call.deadline))
        .await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-billing", 1))
        .await?;
    if claimed.len() != 1 {
        return Err(ConformanceError::Setup {
            what: "the responder claims the queued call",
        });
    }
    let attempt = unicast_attempt(call.call_id, 1);
    Ok((call, whose, attempt))
}

pub async fn f245_a_move_names_the_op_pattern_and_admission_of_its_call_and_the_op_and_group_of_its_attempts<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_wait_a_dispatch_and_a_cancel_name_their_call(factory).await?;
    a_result_and_its_replay_name_their_call_and_attempt(factory).await?;
    a_resolution_names_its_call_and_attempt(factory).await
}

async fn a_wait_a_dispatch_and_a_cancel_name_their_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let id = call.call_id;
    let until = later(whose.admitted_at, WAIT_FOR);
    let mut time = Passing::new();

    time.on(&fixture).await?;
    let waited = applied(backend.wait(&id, until, None).await?)?;
    whose.is_named_by("a wait", &waited, 0);
    time.on(&fixture).await?;
    let waited_again = applied(backend.wait(&id, until, None).await?)?;
    whose.is_named_by("a wait sent again", &waited_again, 0);

    let responder = responder_in(backend, "billing", BILLING).await?;
    time.on(&fixture).await?;
    let dispatched = applied(
        backend
            .dispatch(&id, dispatch_to(&group(BILLING), call.deadline))
            .await?,
    )?;
    whose.is_named_by("a dispatch", &dispatched, 0);
    time.on(&fixture).await?;
    backend
        .claim_invocations(claim_request(&responder, "claim-billing", 1))
        .await?;

    time.on(&fixture).await?;
    let stopping = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel of a running call", &stopping, 1);
    time.on(&fixture).await?;
    let stopping_again = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel sent again", &stopping_again, 1);

    time.on(&fixture).await?;
    let ended = accepted(
        backend
            .complete(
                &unicast_attempt(id, 1),
                AttemptResult::Cancelled,
                Next::Final,
            )
            .await?,
    )?;
    whose.is_named_by("the acknowledgement of the cancel", &ended, 1);
    time.on(&fixture).await?;
    let finished_again = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel of a finished call", &finished_again, 0);
    Ok(())
}

async fn a_result_and_its_replay_name_their_call_and_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, whose, attempt) = running(&fixture, ExchangePattern::StreamRequest).await?;
    let mut time = Passing::new();

    time.on(&fixture).await?;
    let first = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    whose.is_named_by("a result", &first, 1);
    time.on(&fixture).await?;
    let replay = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    whose.is_named_by("the same result sent again", &replay, 1);
    assert_eq!(
        (
            first.attempts.first().map(|attempt| attempt.entered),
            replay.attempts.first().map(|attempt| attempt.entered)
        ),
        (Some(AttemptPhase::Ended), Some(AttemptPhase::Ended))
    );
    Ok(())
}

async fn a_resolution_names_its_call_and_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
    fixture
        .clock()
        .set(later(backend.now().await?, ATTEMPT_LEASE_TTL))?;
    let lost = applied(
        backend
            .resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt),
                next: Next::Final,
            })
            .await?,
    )?;
    whose.is_named_by("the loss of an attempt", &lost, 1);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let queue_expires_at = later(whose.admitted_at, QUEUE_FOR);
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group(BILLING), queue_expires_at),
        )
        .await?;
    fixture.clock().set(queue_expires_at)?;
    let expired = applied(
        backend
            .resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: decided(OutcomeCode::NoResponders, ""),
                },
                target: ResolveTarget::Attempt(unicast_attempt(call.call_id, 1)),
                next: Next::Final,
            })
            .await?,
    )?;
    whose.is_named_by("a queue expiry", &expired, 0);
    Ok(())
}

pub async fn f246_a_move_of_a_broadcast_names_the_group_of_the_branch_whose_attempt_it_names<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    let id = call.call_id;
    let eu = responder_in(backend, "eu", "eu").await?;
    let us = responder_in(backend, "us", "us").await?;
    let mut time = Passing::new();

    time.on(&fixture).await?;
    let dispatched = applied(
        backend
            .dispatch(
                &id,
                broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline),
            )
            .await?,
    )?;
    whose.is_named_by("the dispatch of a Broadcast", &dispatched, 0);
    time.on(&fixture).await?;
    backend
        .claim_invocations(claim_request(&eu, "claim-eu", 1))
        .await?;
    time.on(&fixture).await?;
    backend
        .claim_invocations(claim_request(&us, "claim-us", 1))
        .await?;

    let eu_attempt = branch_attempt(id, "eu");
    time.on(&fixture).await?;
    let eu_ok = accepted(
        backend
            .complete(&eu_attempt, ok_result("eu"), Next::Final)
            .await?,
    )?;
    in_group("the result of the eu branch", &whose, "eu", &eu_ok);
    time.on(&fixture).await?;
    let eu_again = accepted(
        backend
            .complete(&eu_attempt, ok_result("eu"), Next::Final)
            .await?,
    )?;
    in_group("the same result sent again", &whose, "eu", &eu_again);

    time.on(&fixture).await?;
    let stopping = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    in_group(
        "a cancel of the branch still running",
        &whose,
        "us",
        &stopping,
    );
    time.on(&fixture).await?;
    let finished_again = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel sent again", &finished_again, 0);
    Ok(())
}

fn branch_attempt(call_id: ostrel_proto::identifiers::CallId, name: &str) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: ostrel_proto::identifiers::Branch::Group(group(name)),
        attempt: unicast_attempt(call_id, 1).attempt,
    }
}

/// Like [`Whose::is_named_by`] for a move of exactly one attempt, of the branch `name`.
fn in_group(what: &str, whose: &Whose, name: &str, moved: &Moved) {
    let of_branch = Whose {
        op: whose.op.clone(),
        exchange_pattern: whose.exchange_pattern,
        admitted_at: whose.admitted_at,
        group: group(name),
    };
    of_branch.is_named_by(what, moved, 1);
}
