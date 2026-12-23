use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ostrel_auth::user_auth::{MonotonicNow, REFUSAL_LOG_INTERVAL, RefusalLog};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};

use super::backend_confirmation::{
    BackendConfirmation, PROBE_INTERVAL, UNCONFIRMED_ATTEMPTS_TO_OPEN,
};
use super::mod_test::{Fixture, fixture, pipeline};
use super::*;
use crate::metrics::{BuildInfo, Metrics};
use crate::test_backend::{AdmitGate, AdmitReply, FakeCall};
use crate::test_support::logging;

const SAID: &str = "admissions are refused: the Backend does not confirm them";

/// A confirmation on a clock the test moves, in microseconds.
fn confirmation_on(clock: &Arc<AtomicU64>) -> BackendConfirmation {
    let clock = Arc::clone(clock);
    let now: MonotonicNow = Arc::new(move || Duration::from_micros(clock.load(Ordering::SeqCst)));
    BackendConfirmation::new(Arc::clone(&now), RefusalLog::new(REFUSAL_LOG_INTERVAL, now))
}

/// A request whose deadline is under the least time a try needs.
fn with_too_little_time(fixture: &Fixture) -> AdmissionRequest {
    let mut request = fixture.request.clone();
    request.options.timeout = Some(prost_types::Duration {
        seconds: 0,
        nanos: 50_000_000,
    });
    request
}

fn pass(clock: &AtomicU64, by: Duration) {
    clock.fetch_add(
        u64::try_from(by.as_micros()).expect("the span fits"),
        Ordering::SeqCst,
    );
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

fn series_value(metrics: &Metrics, name: &str, label: Option<&str>) -> Option<f64> {
    metrics
        .render()
        .lines()
        .filter(|line| line.starts_with(name))
        .find(|line| label.is_none_or(|label| line.contains(label)))
        .and_then(|line| line.rsplit_once(' '))
        .and_then(|(_series, value)| value.parse().ok())
}

fn admits_made(fixture: &Fixture) -> usize {
    fixture
        .backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Admit(_)))
        .count()
}

/// An admission whose every try is a reply the Backend never confirms.
async fn admit_unconfirmed(pipeline: &AdmissionPipeline<'_>, fixture: &Fixture) -> AdmissionError {
    fixture
        .backend
        .script_admits(vec![AdmitReply::Ambiguous { executed: false }; 3]);
    pipeline
        .admit(fixture.request.clone())
        .await
        .expect_err("the admission is refused")
}

/// Three unconfirmed attempts, which is all it takes for the node to refuse admissions ahead of the Backend.
async fn open_without_a_probe(pipeline: &AdmissionPipeline<'_>, fixture: &Fixture) {
    let refused = admit_unconfirmed(pipeline, fixture).await;
    assert!(
        matches!(refused, AdmissionError::BackendAmbiguous { .. }),
        "{refused:?}"
    );
    fixture.backend.take_calls();
}

/// Refusing, with the probe that follows the opening spent on an unconfirmed admission, so the next probe is an
/// interval away.
async fn open(pipeline: &AdmissionPipeline<'_>, fixture: &Fixture) {
    open_without_a_probe(pipeline, fixture).await;
    let probe = admit_unconfirmed(pipeline, fixture).await;
    assert!(
        matches!(probe, AdmissionError::BackendAmbiguous { .. }),
        "{probe:?}"
    );
    fixture.backend.take_calls();
}

fn nothing_sent(fixture: &Fixture) {
    let sent = fixture.backend.take_calls();
    assert!(sent.is_empty(), "the Backend was sent {sent:?}");
}

fn refused_ahead(refused: &Result<impl std::fmt::Debug, AdmissionError>) -> bool {
    matches!(refused, Err(AdmissionError::BackendNotConfirming))
}

#[test]
fn a_refusal_ahead_of_the_backend_is_unavailable_never_run_and_has_its_own_code() {
    let outcome = AdmissionError::BackendNotConfirming.outcome();

    assert_eq!(outcome.code(), OutcomeCode::Unavailable);
    assert_eq!(outcome.executed(), Executed::No);
    assert_eq!(outcome.detail_code, "BACKEND_NOT_CONFIRMING");
    assert!(
        outcome.detail.contains("probing"),
        "the detail says the node is probing: {}",
        outcome.detail
    );
    assert_eq!(
        AdmissionError::BackendNotConfirming.counted_outcome(),
        Some(OutcomeCode::Unavailable)
    );
}

#[tokio::test(start_paused = true)]
async fn three_unconfirmed_attempts_open_it_and_the_next_admission_is_refused_before_any_backend_command()
 {
    assert_eq!(UNCONFIRMED_ATTEMPTS_TO_OPEN, 3);
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;

    let refused = pipeline.admit(fixture.request.clone()).await;

    assert!(refused_ahead(&refused), "{refused:?}");
    nothing_sent(&fixture);
}

#[tokio::test(start_paused = true)]
async fn two_unconfirmed_attempts_and_a_confirmed_one_do_not_open_it() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    fixture.backend.script_admits([
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::Apply,
    ]);
    let admitted = pipeline.admit(fixture.request.clone()).await;
    assert!(admitted.is_ok(), "{admitted:?}");
    fixture.backend.take_calls();
    fixture.backend.script_admits([
        AdmitReply::Ambiguous { executed: false },
        AdmitReply::Ambiguous { executed: false },
    ]);

    let again = pipeline.admit(fixture.request.clone()).await;
    let after = pipeline.admit(fixture.request.clone()).await;

    assert!(again.is_ok(), "{again:?}");
    assert!(after.is_ok(), "{after:?}");
}

#[tokio::test(start_paused = true)]
async fn a_backend_that_lost_the_replies_of_three_attempts_opens_it() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        fixture
            .backend
            .script_admits([AdmitReply::Ambiguous { executed: true }]);
        let refused = pipeline.admit(with_too_little_time(&fixture)).await;
        assert!(
            matches!(refused, Err(AdmissionError::BackendAmbiguous { .. })),
            "{refused:?}"
        );
    }
    fixture.backend.take_calls();

    let probe = admit_unconfirmed(&pipeline, &fixture).await;
    fixture.backend.take_calls();
    let refused = pipeline.admit(fixture.request.clone()).await;

    assert!(
        matches!(probe, AdmissionError::BackendAmbiguous { .. }),
        "{probe:?}"
    );
    assert!(refused_ahead(&refused), "{refused:?}");
    nothing_sent(&fixture);
}

#[tokio::test(start_paused = true)]
async fn calls_ending_at_their_own_deadline_do_not_open_it_against_a_backend_that_is_only_slower_than_they_are()
 {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    for _ in 0..=UNCONFIRMED_ATTEMPTS_TO_OPEN {
        fixture.backend.script_admits([AdmitReply::NoAnswer]);
        let ended = pipeline.admit(with_too_little_time(&fixture)).await;
        assert!(
            matches!(ended, Err(AdmissionError::BackendAmbiguous { .. })),
            "{ended:?}"
        );
    }
    fixture.backend.take_calls();

    let first = pipeline.admit(fixture.request.clone()).await;
    let second = pipeline.admit(fixture.request.clone()).await;

    assert!(first.is_ok(), "{first:?}");
    assert!(second.is_ok(), "{second:?}");
    assert_eq!(admits_made(&fixture), 2);
}

#[tokio::test(start_paused = true)]
async fn an_admission_with_too_little_time_is_refused_without_taking_the_probe_slot() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;
    pass(&clock, PROBE_INTERVAL);

    let doomed = pipeline.admit(with_too_little_time(&fixture)).await;
    assert!(refused_ahead(&doomed), "{doomed:?}");
    nothing_sent(&fixture);
    let probe = pipeline.admit(fixture.request.clone()).await;

    assert!(probe.is_ok(), "{probe:?}");
    assert_eq!(admits_made(&fixture), 1);
}

#[tokio::test(start_paused = true)]
async fn the_first_admission_after_it_opened_probes_without_waiting_for_the_interval() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open_without_a_probe(&pipeline, &fixture).await;

    let probe = pipeline.admit(fixture.request.clone()).await;

    assert!(probe.is_ok(), "{probe:?}");
    assert_eq!(admits_made(&fixture), 1);
}

#[tokio::test(start_paused = true)]
async fn opening_and_closing_are_said_in_the_log() {
    let (logs, _logging) = logging();
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open_without_a_probe(&pipeline, &fixture).await;
    assert_eq!(
        logs.lines_with("recent admissions went unconfirmed").len(),
        1
    );
    pass(&clock, REFUSAL_LOG_INTERVAL);

    let probe = pipeline.admit(fixture.request.clone()).await;

    assert!(probe.is_ok(), "{probe:?}");
    assert_eq!(
        logs.lines_with("the Backend confirms admissions again")
            .len(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn attempts_proved_not_executed_neither_open_it_nor_reset_its_count() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    for _ in 0..=UNCONFIRMED_ATTEMPTS_TO_OPEN {
        fixture
            .backend
            .script_admits(vec![AdmitReply::NotExecuted; 3]);
        let refused = pipeline.admit(fixture.request.clone()).await;
        assert!(
            matches!(refused, Err(AdmissionError::Unavailable)),
            "{refused:?}"
        );
    }

    let unconfirmed = AdmitReply::Ambiguous { executed: false };
    for replies in [
        [
            unconfirmed.clone(),
            unconfirmed.clone(),
            AdmitReply::NotExecuted,
        ],
        [
            unconfirmed,
            AdmitReply::NotExecuted,
            AdmitReply::NotExecuted,
        ],
    ] {
        fixture.backend.script_admits(replies);
        let refused = pipeline.admit(fixture.request.clone()).await;
        assert!(
            matches!(refused, Err(AdmissionError::BackendAmbiguous { .. })),
            "{refused:?}"
        );
    }
    fixture.backend.take_calls();
    let probe = admit_unconfirmed(&pipeline, &fixture).await;
    assert!(
        matches!(probe, AdmissionError::BackendAmbiguous { .. }),
        "{probe:?}"
    );
    fixture.backend.take_calls();

    let after = pipeline.admit(fixture.request.clone()).await;

    assert!(refused_ahead(&after), "{after:?}");
    nothing_sent(&fixture);
}

#[tokio::test(start_paused = true)]
async fn an_attempt_not_executed_does_not_close_it() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;
    pass(&clock, PROBE_INTERVAL);
    fixture
        .backend
        .script_admits(vec![AdmitReply::NotExecuted; 3]);
    let probe = pipeline.admit(fixture.request.clone()).await;
    assert!(
        matches!(probe, Err(AdmissionError::Unavailable)),
        "{probe:?}"
    );
    fixture.backend.take_calls();

    let refused = pipeline.admit(fixture.request.clone()).await;

    assert!(refused_ahead(&refused), "{refused:?}");
    nothing_sent(&fixture);
}

#[tokio::test(start_paused = true)]
async fn while_open_the_first_admission_probes_and_a_confirmed_probe_closes_it() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;
    pass(&clock, PROBE_INTERVAL);

    let probe = pipeline.admit(fixture.request.clone()).await;

    assert!(probe.is_ok(), "{probe:?}");
    assert_eq!(admits_made(&fixture), 1);
    let next = pipeline.admit(fixture.request.clone()).await;
    let after = pipeline.admit(fixture.request.clone()).await;
    assert!(next.is_ok(), "{next:?}");
    assert!(after.is_ok(), "{after:?}");
    assert_eq!(admits_made(&fixture), 2);
}

#[tokio::test(start_paused = true)]
async fn an_unconfirmed_probe_keeps_it_open_and_the_next_probe_comes_an_interval_later() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;
    pass(&clock, PROBE_INTERVAL);

    let probe = admit_unconfirmed(&pipeline, &fixture).await;
    assert!(
        matches!(probe, AdmissionError::BackendAmbiguous { .. }),
        "{probe:?}"
    );
    fixture.backend.take_calls();
    let within = pipeline.admit(fixture.request.clone()).await;
    assert!(refused_ahead(&within), "{within:?}");
    nothing_sent(&fixture);

    pass(&clock, PROBE_INTERVAL);
    let later = pipeline.admit(fixture.request.clone()).await;

    assert!(later.is_ok(), "{later:?}");
    assert_eq!(admits_made(&fixture), 1);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_ahead_of_the_backend_is_counted_refused_unavailable_and_not_unconfirmed() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;
    let unconfirmed = series_value(&metrics, "ostrel_unconfirmed_admissions_total", None);
    assert_eq!(unconfirmed, Some(2.0));

    for _ in 0..2 {
        let refused = pipeline.admit(fixture.request.clone()).await;
        assert!(refused_ahead(&refused), "{refused:?}");
    }

    assert_eq!(
        series_value(
            &metrics,
            "ostrel_calls_total",
            Some("outcome=\"UNAVAILABLE\"")
        ),
        Some(2.0)
    );
    assert_eq!(
        series_value(&metrics, "ostrel_unconfirmed_admissions_total", None),
        unconfirmed
    );
}

#[tokio::test(start_paused = true)]
async fn refusals_ahead_of_the_backend_are_said_with_the_others_once_in_the_interval() {
    let (logs, _logging) = logging();
    let fixture = fixture().await;
    let refusals_clock = Arc::new(AtomicU64::new(0));
    let reading = Arc::clone(&refusals_clock);
    let refusals = RefusalLog::new(
        REFUSAL_LOG_INTERVAL,
        Arc::new(move || Duration::from_micros(reading.load(Ordering::SeqCst))),
    );
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture)
        .saying_refusals_by(refusals)
        .refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;

    for _ in 0..3 {
        let refused = pipeline.admit(fixture.request.clone()).await;
        assert!(refused_ahead(&refused), "{refused:?}");
    }

    let said = logs.lines_with(SAID);
    assert_eq!(said.len(), 1, "{said:?}");
    pass(&refusals_clock, REFUSAL_LOG_INTERVAL);
    let refused = pipeline.admit(fixture.request.clone()).await;
    assert!(refused_ahead(&refused), "{refused:?}");
    let said = logs.lines_with(SAID);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].contains("refusals_not_said=4"), "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn of_two_admissions_racing_for_the_probe_exactly_one_probes() {
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).refusing_while_unconfirmed_by(confirmation_on(&clock));
    open(&pipeline, &fixture).await;
    pass(&clock, PROBE_INTERVAL);
    let held = Arc::new(AdmitGate::default());
    fixture.backend.script_admits([AdmitReply::Held {
        gate: Arc::clone(&held),
        then: Box::new(AdmitReply::Apply),
    }]);

    let (first, second, ()) = tokio::join!(
        pipeline.admit(fixture.request.clone()),
        pipeline.admit(fixture.request.clone()),
        async {
            held.entered().await;
            held.release();
        },
    );

    let refused_ahead_count = [&first, &second]
        .iter()
        .filter(|answer| refused_ahead(answer))
        .count();
    assert_eq!(refused_ahead_count, 1, "{first:?} {second:?}");
    assert_eq!(admits_made(&fixture), 1);
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
}
