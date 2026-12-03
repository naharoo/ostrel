use std::future::ready;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::conformance::recording_backend::RecordingBackend;
use crate::{BackendError, BoxError, Clock};

#[derive(Default)]
struct CountingFactory {
    created: AtomicUsize,
}

impl BackendFactory for CountingFactory {
    type Backend = RecordingBackend;

    fn create(
        &self,
        clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<RecordingBackend, BoxError>> + Send {
        self.created.fetch_add(1, Ordering::SeqCst);
        ready(Ok(RecordingBackend::new(clock)))
    }
}

struct FailingFactory;

#[derive(Debug, thiserror::Error)]
#[error("no backend today")]
struct NoBackend;

impl BackendFactory for FailingFactory {
    type Backend = RecordingBackend;

    fn create(
        &self,
        _clock: Arc<ManualClock>,
    ) -> impl Future<Output = Result<RecordingBackend, BoxError>> + Send {
        ready(Err(BoxError::from(NoBackend)))
    }
}

#[test]
fn conformance_start_is_the_first_microsecond_of_2026() {
    assert_eq!(conformance_start().unix_micros(), 1_767_225_600_000_000);
}

#[tokio::test]
async fn the_clock_starts_at_the_conformance_start() {
    let fixture = ConformanceFixture::new(&CountingFactory::default())
        .await
        .unwrap();

    assert_eq!(fixture.clock().now(), conformance_start());
}

#[tokio::test]
async fn the_backend_reads_time_from_the_fixture_clock() {
    let fixture = ConformanceFixture::new(&CountingFactory::default())
        .await
        .unwrap();

    let advanced = fixture.clock().advance(Duration::from_secs(3)).unwrap();

    assert_eq!(fixture.backend().now().await.unwrap(), advanced);
}

#[tokio::test]
async fn each_fixture_creates_its_own_backend() {
    let factory = CountingFactory::default();

    let first = ConformanceFixture::new(&factory).await.unwrap();
    let second = ConformanceFixture::new(&factory).await.unwrap();
    first.backend().now().await.unwrap();

    assert_eq!(factory.created.load(Ordering::SeqCst), 2);
    assert_eq!(first.backend().inner().calls(), vec!["now"]);
    assert_eq!(second.backend().inner().calls(), Vec::<&str>::new());
}

#[tokio::test]
async fn each_fixture_has_its_own_clock() {
    let factory = CountingFactory::default();
    let first = ConformanceFixture::new(&factory).await.unwrap();
    let second = ConformanceFixture::new(&factory).await.unwrap();

    first.clock().advance(Duration::from_secs(1)).unwrap();

    assert_eq!(second.backend().now().await.unwrap(), conformance_start());
}

#[tokio::test]
async fn a_fixture_starts_without_faults() {
    let fixture = ConformanceFixture::new(&CountingFactory::default())
        .await
        .unwrap();

    fixture.backend().now().await.unwrap();

    assert_eq!(fixture.backend().inner().calls(), vec!["now"]);
}

#[tokio::test]
async fn the_fixture_faults_are_the_ones_its_backend_injects() {
    let fixture = ConformanceFixture::new(&CountingFactory::default())
        .await
        .unwrap();

    fixture.faults().make_unavailable(1);

    assert!(matches!(
        fixture.backend().now().await,
        Err(BackendError::NotExecuted { .. })
    ));
}

#[tokio::test]
async fn a_failing_factory_fails_the_fixture_with_its_cause() {
    let failed = ConformanceFixture::new(&FailingFactory).await;

    let Err(ConformanceError::Factory { source }) = failed else {
        panic!("expected a factory error");
    };
    assert_eq!(
        source
            .downcast_ref::<NoBackend>()
            .map(|error| error.to_string()),
        Some("no backend today".to_owned())
    );
}
