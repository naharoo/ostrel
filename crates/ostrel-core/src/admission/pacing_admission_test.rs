use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::Duration;

use ostrel_auth::user_auth::{MonotonicNow, REFUSAL_LOG_INTERVAL, RefusalLog};
use ostrel_backend::types::{LeaseState, RegRenewal, SessionId};
use ostrel_gateway_proto::identifiers::RegId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_registry::op_policy::ClusterPolicy;

use super::backend_confirmation::BackendConfirmation;
use super::mod_test::{Fixture, fixture, pipeline};
use super::pacing::AdmissionPacing;
use super::*;
use crate::metrics::{BuildInfo, Metrics};
use crate::responders::ResponderSessions;
use crate::test_backend::{AdmitGate, AdmitReply, FakeCall};
use crate::test_support::{authz_defaults, config};

type Admitting<'a> = Pin<Box<dyn Future<Output = Result<AdmittedCall, AdmissionError>> + 'a>>;

fn admitting<'a>(pipeline: &'a AdmissionPipeline<'_>, fixture: &Fixture) -> Admitting<'a> {
    Box::pin(pipeline.admit(fixture.request.clone()))
}

async fn poll_once<F: Future + ?Sized>(future: &mut Pin<Box<F>>) -> Poll<F::Output> {
    std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await
}

fn metrics_of(fixture: &Fixture) -> Arc<Metrics> {
    Arc::new(Metrics::new(
        fixture.request.node_id,
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ))
}

fn refusals(metrics: &Metrics, reason: &str) -> Option<f64> {
    metrics
        .render()
        .lines()
        .filter(|line| line.starts_with("ostrel_admission_refusals_total"))
        .find(|line| line.contains(&format!("reason=\"{reason}\"")))
        .and_then(|line| line.rsplit_once(' '))
        .and_then(|(_series, value)| value.parse().ok())
}

fn admits_made(fixture: &Fixture) -> Vec<CallId> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Admit(new_call) = call {
                Some(new_call.call_id)
            } else {
                None
            }
        })
        .collect()
}

/// An admission that is inside the Backend, held there until the gate is released.
fn held_in_the_backend(fixture: &Fixture) -> Arc<AdmitGate> {
    let gate = Arc::new(AdmitGate::default());
    fixture.backend.script_admits([AdmitReply::Held {
        gate: Arc::clone(&gate),
        then: Box::new(AdmitReply::Apply),
    }]);
    gate
}

fn paced(queue_bound: u32, max_in_flight: u32) -> AdmissionPacing {
    AdmissionPacing::new(queue_bound, max_in_flight).expect("the limits are positive")
}

#[test]
fn the_pacing_refusals_are_unavailable_never_run_and_each_has_its_own_code() {
    let full = AdmissionError::AdmissionQueueFull.outcome();
    let late = AdmissionError::AdmissionDeadlinePassed.outcome();

    assert_eq!(full.code(), OutcomeCode::Unavailable);
    assert_eq!(full.executed(), Executed::No);
    assert_eq!(full.detail_code, "ADMISSION_QUEUE_FULL");
    assert_eq!(late.code(), OutcomeCode::Unavailable);
    assert_eq!(late.executed(), Executed::No);
    assert_eq!(late.detail_code, "ADMISSION_DEADLINE_PASSED");
    assert_eq!(
        AdmissionError::AdmissionQueueFull.counted_outcome(),
        Some(OutcomeCode::Unavailable)
    );
    assert_eq!(
        AdmissionError::AdmissionDeadlinePassed.counted_outcome(),
        Some(OutcomeCode::Unavailable)
    );
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_refuses_the_admission_with_the_exact_outcome_and_sends_the_backend_nothing() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);
    let pacing = paced(1, 1).measured_by(Arc::clone(&metrics));
    let pipeline = pipeline(&fixture)
        .paced_by(pacing.clone())
        .measured_by(Arc::clone(&metrics));
    let gate = held_in_the_backend(&fixture);
    let mut running = admitting(&pipeline, &fixture);
    let mut queued = admitting(&pipeline, &fixture);
    assert!(poll_once(&mut running).await.is_pending());
    assert!(poll_once(&mut queued).await.is_pending());
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    let sent = admits_made(&fixture);
    assert_eq!(sent.len(), 1, "only the admission with a place is sent");

    let mut refused = admitting(&pipeline, &fixture);
    let Poll::Ready(Err(refusal)) = poll_once(&mut refused).await else {
        panic!("the third admission is refused at once");
    };

    assert!(
        matches!(refusal, AdmissionError::AdmissionQueueFull),
        "{refusal:?}"
    );
    let outcome = refusal.outcome();
    assert_eq!(outcome.code(), OutcomeCode::Unavailable);
    assert_eq!(outcome.executed(), Executed::No);
    assert_eq!(outcome.detail_code, "ADMISSION_QUEUE_FULL");
    assert_eq!(admits_made(&fixture), Vec::<CallId>::new());
    assert_eq!(refusals(&metrics, "queue_full"), Some(1.0));
    assert_eq!(refusals(&metrics, "deadline_passed"), Some(0.0));
    assert_eq!(refusals(&metrics, "backend_unconfirmed"), Some(0.0));
    gate.release();
    let first = poll_once(&mut running).await;
    assert!(matches!(first, Poll::Ready(Ok(_))), "{first:?}");
    let second = poll_once(&mut queued).await;
    assert!(matches!(second, Poll::Ready(Ok(_))), "{second:?}");
    assert_eq!(
        admits_made(&fixture).len(),
        1,
        "the queued admission is sent once a place is free, the refused one never"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn an_admission_whose_deadline_passes_while_it_waits_is_refused_and_never_reaches_the_backend()
 {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);
    let pacing = paced(4, 1).measured_by(Arc::clone(&metrics));
    let pipeline = pipeline(&fixture)
        .paced_by(pacing.clone())
        .measured_by(Arc::clone(&metrics));
    let gate = held_in_the_backend(&fixture);
    let mut running = admitting(&pipeline, &fixture);
    assert!(poll_once(&mut running).await.is_pending());
    let mut hurried_request = fixture.request.clone();
    hurried_request.options.timeout = Some(prost_types::Duration {
        seconds: 1,
        nanos: 0,
    });
    let mut hurried: Admitting<'_> = Box::pin(pipeline.admit(hurried_request));
    assert!(poll_once(&mut hurried).await.is_pending());
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    assert_eq!(admits_made(&fixture).len(), 1);

    tokio::time::advance(Duration::from_secs(1)).await;
    let Poll::Ready(Err(refusal)) = poll_once(&mut hurried).await else {
        panic!("the admission is refused when its deadline passes");
    };

    assert!(
        matches!(refusal, AdmissionError::AdmissionDeadlinePassed),
        "{refusal:?}"
    );
    let outcome = refusal.outcome();
    assert_eq!(outcome.code(), OutcomeCode::Unavailable);
    assert_eq!(outcome.executed(), Executed::No);
    assert_eq!(outcome.detail_code, "ADMISSION_DEADLINE_PASSED");
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 0));
    assert_eq!(refusals(&metrics, "deadline_passed"), Some(1.0));
    gate.release();
    let first = poll_once(&mut running).await;
    assert!(matches!(first, Poll::Ready(Ok(_))), "{first:?}");
    assert_eq!(
        admits_made(&fixture),
        Vec::<CallId>::new(),
        "the refused admission was never sent"
    );
}

#[tokio::test(start_paused = true)]
async fn queued_admissions_reach_the_backend_in_the_order_they_arrived() {
    let fixture = fixture().await;
    let pacing = paced(4, 1);
    let pipeline = pipeline(&fixture).paced_by(pacing.clone());
    let gate = held_in_the_backend(&fixture);
    let mut first = admitting(&pipeline, &fixture);
    let mut second = admitting(&pipeline, &fixture);
    let mut third = admitting(&pipeline, &fixture);
    for arrival in [&mut first, &mut second, &mut third] {
        assert!(poll_once(arrival).await.is_pending());
    }
    assert_eq!(pacing.queued(), 2);

    gate.release();
    let Poll::Ready(Ok(first)) = poll_once(&mut first).await else {
        panic!("the first admission is admitted");
    };
    assert!(poll_once(&mut third).await.is_pending());
    let Poll::Ready(Ok(second)) = poll_once(&mut second).await else {
        panic!("the second admission is admitted");
    };
    let Poll::Ready(Ok(third)) = poll_once(&mut third).await else {
        panic!("the third admission is admitted");
    };

    let sent = admits_made(&fixture);
    assert_eq!(sent, vec![first.call_id, second.call_id, third.call_id]);
}

#[tokio::test(start_paused = true)]
async fn renewals_of_running_calls_reach_the_backend_while_the_queue_is_full() {
    let fixture = fixture().await;
    let pacing = paced(1, 1);
    let pipeline = pipeline(&fixture).paced_by(pacing.clone());
    let gate = held_in_the_backend(&fixture);
    let mut running = admitting(&pipeline, &fixture);
    let mut queued = admitting(&pipeline, &fixture);
    assert!(poll_once(&mut running).await.is_pending());
    assert!(poll_once(&mut queued).await.is_pending());
    let mut refused = admitting(&pipeline, &fixture);
    assert!(matches!(
        poll_once(&mut refused).await,
        Poll::Ready(Err(AdmissionError::AdmissionQueueFull))
    ));
    fixture.backend.take_calls();
    let cluster = config();
    let policy = Arc::new(ClusterPolicy::from_config(&cluster).expect("a valid cluster policy"));
    let defaults = authz_defaults();
    let sessions = ResponderSessions::new(
        &fixture.backend,
        &fixture.latest,
        policy,
        &fixture.clock,
        &fixture.cel,
        &defaults,
        &cluster.responders,
        &cluster.caps,
        fixture.request.node_id,
    );
    let session = SessionId::try_from("session-1").expect("a session id");
    let renewal = RegRenewal {
        reg_id: RegId::generate(),
        advertised_credits: 3,
    };

    let renewed = sessions
        .ask_to_renew(&session, std::slice::from_ref(&renewal))
        .await
        .expect("the renewal is answered");

    assert_eq!(renewed, vec![(renewal.reg_id, LeaseState::Gone)]);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Renew {
            session,
            regs: vec![renewal],
        }],
        "the renewal went to the Backend beside a full queue and a cap held"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    gate.release();
    let first = poll_once(&mut running).await;
    assert!(matches!(first, Poll::Ready(Ok(_))), "{first:?}");
}

/// A confirmation on a clock the test holds still, in microseconds.
fn confirmation_on(clock: &Arc<AtomicU64>) -> BackendConfirmation {
    let clock = Arc::clone(clock);
    let now: MonotonicNow = Arc::new(move || Duration::from_micros(clock.load(Ordering::SeqCst)));
    BackendConfirmation::new(Arc::clone(&now), RefusalLog::new(REFUSAL_LOG_INTERVAL, now))
}

/// A confirmation that refuses ahead of the Backend with the probe it grants once already taken.
fn refusing_ahead() -> BackendConfirmation {
    let confirmation = confirmation_on(&Arc::new(AtomicU64::new(0)));
    for _ in 0..3 {
        confirmation.unconfirmed();
    }
    assert!(
        confirmation.admits(Duration::from_secs(10)),
        "the first admission after it opened is the probe"
    );
    confirmation
}

#[tokio::test(start_paused = true)]
async fn the_refusal_for_an_unconfirming_backend_comes_before_the_queue_and_takes_no_place() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);
    let pacing = paced(1, 1).measured_by(Arc::clone(&metrics));
    let pipeline = pipeline(&fixture)
        .refusing_while_unconfirmed_by(refusing_ahead())
        .paced_by(pacing.clone())
        .measured_by(Arc::clone(&metrics));
    let mut refused = admitting(&pipeline, &fixture);

    let answer = poll_once(&mut refused).await;

    assert!(
        matches!(
            answer,
            Poll::Ready(Err(AdmissionError::BackendNotConfirming))
        ),
        "{answer:?}"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (0, 0));
    assert_eq!(admits_made(&fixture), Vec::<CallId>::new());
    assert_eq!(refusals(&metrics, "backend_unconfirmed"), Some(1.0));
    assert_eq!(refusals(&metrics, "queue_full"), Some(0.0));
}

#[tokio::test(start_paused = true)]
async fn an_unconfirming_backend_is_told_before_a_full_queue_is() {
    let fixture = fixture().await;
    let confirmation = confirmation_on(&Arc::new(AtomicU64::new(0)));
    let pacing = paced(1, 1);
    let pipeline = pipeline(&fixture)
        .refusing_while_unconfirmed_by(confirmation.clone())
        .paced_by(pacing.clone());
    let gate = held_in_the_backend(&fixture);
    let mut running = admitting(&pipeline, &fixture);
    let mut queued = admitting(&pipeline, &fixture);
    assert!(poll_once(&mut running).await.is_pending());
    assert!(poll_once(&mut queued).await.is_pending());
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    for _ in 0..3 {
        confirmation.unconfirmed();
    }
    assert!(
        confirmation.admits(Duration::from_secs(10)),
        "the first admission after it opened is the probe"
    );
    let mut arriving = admitting(&pipeline, &fixture);

    let answer = poll_once(&mut arriving).await;

    assert!(
        matches!(
            answer,
            Poll::Ready(Err(AdmissionError::BackendNotConfirming))
        ),
        "the queue is full, and the Backend not confirming is what the caller is told: {answer:?}"
    );
    assert_eq!((pacing.in_flight(), pacing.queued()), (1, 1));
    gate.release();
    let first = poll_once(&mut running).await;
    assert!(matches!(first, Poll::Ready(Ok(_))), "{first:?}");
}
