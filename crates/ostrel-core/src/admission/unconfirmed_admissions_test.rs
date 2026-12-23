use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ostrel_auth::user_auth::{REFUSAL_LOG_INTERVAL, RefusalLog};

use super::mod_test::{Fixture, fixture, group, item_of, limits_fixture, pipeline};
use super::*;
use crate::metrics::{BuildInfo, Metrics};
use crate::test_backend::{AdmitReply, FailingMethod};
use crate::test_support::{logging, op};

const SAID: &str = "admissions are refused: the Backend does not confirm them";
const UNCONFIRMED: &str = "ostrel_unconfirmed_admissions_total";

/// A refusal log on a clock the test moves, in microseconds.
fn refusal_log_on(clock: &Arc<AtomicU64>) -> RefusalLog {
    let clock = Arc::clone(clock);
    RefusalLog::new(
        REFUSAL_LOG_INTERVAL,
        Arc::new(move || Duration::from_micros(clock.load(Ordering::SeqCst))),
    )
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

fn counted(metrics: &Metrics) -> Option<f64> {
    metrics
        .render()
        .lines()
        .find(|line| line.starts_with(UNCONFIRMED))
        .and_then(|line| line.rsplit_once(' '))
        .and_then(|(_series, value)| value.parse().ok())
}

async fn refuse_unavailable(pipeline: &AdmissionPipeline<'_>, fixture: &Fixture) {
    fixture
        .backend
        .script_admits(vec![AdmitReply::NotExecuted; 3]);
    let refused = pipeline.admit(fixture.request.clone()).await;
    assert!(
        matches!(refused, Err(AdmissionError::Unavailable)),
        "{refused:?}"
    );
}

async fn refuse_ambiguous(pipeline: &AdmissionPipeline<'_>, fixture: &Fixture) {
    fixture
        .backend
        .script_admits(vec![AdmitReply::Ambiguous { executed: false }; 3]);
    let refused = pipeline.admit(fixture.request.clone()).await;
    assert!(
        matches!(refused, Err(AdmissionError::BackendAmbiguous { .. })),
        "{refused:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn many_admissions_refused_for_the_backend_are_said_once_in_the_interval_with_how_many_were_left_unsaid()
 {
    let (logs, _logging) = logging();
    let fixture = fixture().await;
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).saying_refusals_by(refusal_log_on(&clock));

    for _ in 0..3 {
        refuse_unavailable(&pipeline, &fixture).await;
    }
    for _ in 0..2 {
        refuse_ambiguous(&pipeline, &fixture).await;
    }
    clock.store(
        u64::try_from(REFUSAL_LOG_INTERVAL.as_micros()).expect("fits"),
        Ordering::SeqCst,
    );
    refuse_unavailable(&pipeline, &fixture).await;

    let said = logs.lines_with(SAID);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("refusals_not_said=0"), "{said:?}");
    assert!(said[1].contains("refusals_not_said=4"), "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn an_admission_refused_for_another_reason_says_nothing_of_the_backend() {
    let (logs, _logging) = logging();
    let mut fixture = fixture().await;
    fixture.request.op = "acme.orders.v1.Orders/NoSuchOp".to_owned();
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture).saying_refusals_by(refusal_log_on(&clock));

    let refused = pipeline.admit(fixture.request.clone()).await;

    assert!(
        matches!(refused, Err(AdmissionError::Rejected(_))),
        "{refused:?}"
    );
    assert_eq!(logs.lines_with(SAID), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_pipeline_given_no_refusal_log_says_nothing_of_the_backend() {
    let (logs, _logging) = logging();
    let fixture = fixture().await;
    let pipeline = pipeline(&fixture);

    refuse_unavailable(&pipeline, &fixture).await;
    refuse_ambiguous(&pipeline, &fixture).await;

    assert_eq!(logs.lines_with(SAID), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_admission_is_counted_and_an_unavailable_one_is_not() {
    let fixture = fixture().await;
    let metrics = metrics_of(&fixture);
    let pipeline = pipeline(&fixture).measured_by(Arc::clone(&metrics));
    assert_eq!(
        counted(&metrics),
        Some(0.0),
        "the series shows from the start"
    );

    refuse_unavailable(&pipeline, &fixture).await;
    assert_eq!(counted(&metrics), Some(0.0));
    refuse_ambiguous(&pipeline, &fixture).await;
    refuse_ambiguous(&pipeline, &fixture).await;

    assert_eq!(counted(&metrics), Some(2.0));
}

#[tokio::test(start_paused = true)]
async fn a_streaming_call_whose_channels_the_backend_did_not_confirm_is_counted_and_said_once() {
    let (logs, _logging) = logging();
    let fixture = limits_fixture("Chat", Some(item_of(5))).await;
    fixture
        .backend
        .set_members(&op("acme.orders.v1.Limits/Chat"), vec![group("eu", 2, 4)]);
    fixture.backend.fail(FailingMethod::Grant, 1);
    let metrics = metrics_of(&fixture);
    let clock = Arc::new(AtomicU64::new(0));
    let pipeline = pipeline(&fixture)
        .measured_by(Arc::clone(&metrics))
        .saying_refusals_by(refusal_log_on(&clock));

    let refused = pipeline.admit(fixture.request.clone()).await;

    assert!(
        matches!(refused, Err(AdmissionError::BackendAmbiguous { .. })),
        "{refused:?}"
    );
    assert_eq!(counted(&metrics), Some(1.0));
    let said = logs.lines_with(SAID);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("refusals_not_said=0"), "{said:?}");
}
