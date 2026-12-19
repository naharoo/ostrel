use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::{FaultyBackend, Hold};
use ostrel_backend::types::{AuditFilter, Page};
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::audit::AuditClock;
use ostrel_gateway_proto::identifiers::{NodeId, Ts};

use super::*;

const BUDGET: Duration = Duration::from_secs(60);
const NOW_MICROS: i64 = 1_800_000_000_000_000;

fn now() -> Ts {
    Ts::try_from(NOW_MICROS).expect("an instant")
}

fn backend() -> &'static FaultyBackend<MemoryBackend> {
    let clock = Arc::new(ManualClock::new(now()));
    Box::leak(Box::new(FaultyBackend::new(MemoryBackend::new(
        clock as Arc<dyn Clock>,
    ))))
}

/// An audit log with one record queued, whose append waits at the returned gate.
async fn audit_with_one_record_held(
    backend: &'static FaultyBackend<MemoryBackend>,
) -> (AuditLog, Arc<Hold>) {
    let hold = backend.faults().hold_audit_appends();
    let now: AuditClock = Arc::new(|| Some(now()));
    let log = AuditLog::stored_in(backend, now);
    let config = ostrel_config::ClusterConfig::from_yaml(
        "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n",
    )
    .expect("the test config parses");
    let canonical = ostrel_config::CanonicalConfig::of(&config).expect("it renders");
    log.record(crate::node::node_started::node_started(
        "1.2.3",
        &canonical,
        NodeId::generate(),
    ));
    tokio::time::timeout(Duration::from_secs(10), hold.until_calls(1))
        .await
        .expect("the append reached the gate");
    (log, hold)
}

#[tokio::test(start_paused = true)]
async fn a_write_that_never_ends_is_waited_for_half_the_time_left_and_said_once() {
    let (logs, _logger) = crate::test_support::logging();
    let began = Instant::now();

    writes_ended(std::future::pending(), began + BUDGET).await;

    assert_eq!(Instant::now() - began, BUDGET / 2);
    assert_eq!(
        logs.text()
            .matches("a write of the control port was still running")
            .count(),
        1,
        "{}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn writes_that_end_before_half_the_time_is_up_are_waited_for_no_longer_and_nothing_is_said() {
    let (logs, _logger) = crate::test_support::logging();
    let began = Instant::now();

    writes_ended(
        async {
            tokio::time::sleep(Duration::from_secs(7)).await;
        },
        began + BUDGET,
    )
    .await;

    assert_eq!(Instant::now() - began, Duration::from_secs(7));
    assert_eq!(logs.text(), "");
}

#[tokio::test(start_paused = true)]
async fn an_audit_log_whose_append_ends_is_finished_as_soon_as_it_has_stored_it() {
    let backend = backend();
    let (log, hold) = audit_with_one_record_held(backend).await;
    let began = Instant::now();

    let (ended_at, ()) = tokio::join!(
        async {
            finish_audit(&log, began + BUDGET).await;
            Instant::now()
        },
        async {
            tokio::time::advance(BUDGET / 2 + Duration::from_millis(1)).await;
            hold.release();
        },
    );

    assert_eq!(ended_at - began, BUDGET / 2 + Duration::from_millis(1));
    let stored = backend
        .audit(
            AuditFilter::default(),
            Page {
                after: None,
                limit: std::num::NonZeroU32::MIN,
            },
        )
        .await
        .expect("the Backend lists its audit records");
    assert_eq!(stored.items.len(), 1, "the record was stored");
}

#[tokio::test(start_paused = true)]
async fn an_audit_log_whose_append_never_answers_is_given_up_on_when_the_time_is_over() {
    let backend = backend();
    let (log, _hold) = audit_with_one_record_held(backend).await;
    let began = Instant::now();

    finish_audit(&log, began + BUDGET).await;

    assert_eq!(Instant::now() - began, BUDGET);
}
