use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::ManualClock;
use ostrel_backend::conformance::FaultyBackend;
use ostrel_proto::identifiers::Ts;

use super::*;
use crate::test_backend::FakeBackend;

const AT: i64 = 1_767_225_600_000_000;

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Written {
    fn text(&self) -> String {
        String::from_utf8(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
        .unwrap()
    }

    fn lines(&self) -> Vec<String> {
        self.text().lines().map(str::to_owned).collect()
    }
}

/// A subscriber for this thread, which the current-thread runtime of each test runs on.
fn captured() -> (Written, tracing::subscriber::DefaultGuard) {
    let written = Written::default();
    let sink = written.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || sink.clone())
        .finish();
    (written, tracing::subscriber::set_default(subscriber))
}

fn entry() -> AuditEntry {
    AuditEntry {
        action: AuditAction::ContractPushed,
        actor: AuditActor {
            surface: "admin_api".to_owned(),
            subject: "ann".to_owned(),
            client_id: "ostrel-cli".to_owned(),
            ip: "10.0.0.1".to_owned(),
        },
        target: "acme.orders.v1".to_owned(),
        details: vec![("summary", "compatible with revision 2".to_owned())],
        outcome: AuditOutcome::Accepted,
        trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
    }
}

struct Fixture {
    backend: &'static FaultyBackend<FakeBackend>,
    log: AuditLog,
}

fn fixture(store_in_backend: bool) -> Fixture {
    let clock = Arc::new(ManualClock::new(Ts::try_from(AT).unwrap()));
    let backend: &'static FaultyBackend<FakeBackend> =
        Box::leak(Box::new(FaultyBackend::new(FakeBackend::new(clock))));
    let now: AuditClock = Arc::new(|| Ts::try_from(AT).unwrap());
    let log = if store_in_backend {
        AuditLog::stored_in(backend, now)
    } else {
        AuditLog::log_only(now)
    };
    Fixture { backend, log }
}

#[tokio::test]
async fn a_record_is_one_log_line_with_every_part_in_plain_text_and_the_same_event_in_the_backend()
{
    let (written, _guard) = captured();
    let fixture = fixture(true);

    fixture.log.record(entry()).await;

    let appended = fixture.backend.inner().appended_audit();
    assert_eq!(appended.len(), 1);
    let event = &appended[0];
    assert_eq!(
        written.lines(),
        vec![format!(
            " INFO ostrel::audit: id={} ts={AT} surface=admin_api subject=ann client_id=ostrel-cli \
             ip=10.0.0.1 action=contract.pushed target=acme.orders.v1 outcome=accepted \
             trace_id=4bf92f3577b34da6a3ce929d0e0e4736 details=summary=compatible with revision 2",
            event.id
        )]
    );
    assert_eq!(event.at_unix_us, AT);
    assert_eq!(event.action, "contract.pushed");
    assert_eq!(event.outcome, "accepted");
    assert_eq!(event.target, "acme.orders.v1");
    assert_eq!(event.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(
        event.actor,
        Some(audit_event::Actor {
            surface: "admin_api".to_owned(),
            subject: "ann".to_owned(),
            client_id: "ostrel-cli".to_owned(),
            ip: "10.0.0.1".to_owned(),
        })
    );
    assert_eq!(
        event.details.as_ref().unwrap().fields["summary"].kind,
        Some(Kind::StringValue("compatible with revision 2".to_owned()))
    );
}

#[tokio::test]
async fn two_records_of_one_entry_have_two_ids() {
    let fixture = fixture(true);

    fixture.log.record(entry()).await;
    fixture.log.record(entry()).await;

    let appended = fixture.backend.inner().appended_audit();
    assert_eq!(appended.len(), 2);
    assert_ne!(appended[0].id, appended[1].id);
}

#[tokio::test]
async fn a_node_that_does_not_store_in_the_backend_writes_the_log_line_alone() {
    let (written, _guard) = captured();
    let fixture = fixture(false);

    fixture.log.record(entry()).await;

    assert_eq!(written.lines().len(), 1, "{}", written.text());
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

#[tokio::test]
async fn the_log_line_is_written_before_the_append_and_a_failed_append_is_reported_and_refuses_nothing()
 {
    let (written, _guard) = captured();
    let fixture = fixture(true);
    let hold = fixture.backend.faults().hold_calls();
    fixture.backend.faults().make_unavailable(1);
    let log = fixture.log;
    let recording = tokio::spawn(async move { log.record(entry()).await });

    hold.until_calls(1).await;

    let before = written.lines();
    assert_eq!(before.len(), 1, "the append is held open: {before:?}");
    assert!(before[0].contains("ostrel::audit: id="), "{before:?}");
    assert!(!recording.is_finished());

    hold.release();
    recording.await.unwrap();

    let after = written.lines();
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0], before[0]);
    let id = before[0]
        .split("id=")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();
    assert!(
        after[1].starts_with(&format!(
            "ERROR ostrel::audit: the audit record was not stored in the Backend; its log line is its only copy id={id} action=contract.pushed error="
        )),
        "{after:?}"
    );
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

#[test]
fn every_action_and_outcome_has_the_name_the_log_and_the_listing_use() {
    assert_eq!(
        [
            AuditAction::ContractPushed,
            AuditAction::ContractPushedForced,
            AuditAction::ContractOwnershipDenied,
            AuditAction::ControlDenied,
            AuditAction::NodeStarted,
        ]
        .map(AuditAction::name),
        [
            "contract.pushed",
            "contract.pushed_forced",
            "contract.ownership_denied",
            "control.denied",
            "node.started",
        ]
    );
    assert_eq!(
        [AuditOutcome::Accepted, AuditOutcome::Denied].map(AuditOutcome::name),
        ["accepted", "denied"]
    );
}

fn first_page() -> Page {
    Page {
        after: None,
        limit: std::num::NonZeroU32::new(10).unwrap(),
    }
}

#[tokio::test]
async fn a_log_that_stores_nothing_has_nothing_to_list() {
    let fixture = fixture(false);

    let listed = fixture
        .log
        .list(AuditFilter::default(), first_page())
        .await;

    assert!(
        matches!(listed, Err(AuditListError::NotStored)),
        "{listed:?}"
    );
}

#[tokio::test]
async fn a_listing_the_backend_cannot_answer_is_the_backends_failure() {
    let fixture = fixture(true);

    let listed = fixture
        .log
        .list(AuditFilter::default(), first_page())
        .await;

    assert!(
        matches!(
            listed,
            Err(AuditListError::Backend(BackendError::Internal { .. }))
        ),
        "{listed:?}"
    );
}

#[tokio::test]
async fn a_stored_event_reads_as_a_record_with_every_part_of_it() {
    let fixture = fixture(true);
    fixture.log.record(entry()).await;
    let event = fixture.backend.inner().appended_audit().remove(0);

    let record = AuditRecord::from(event.clone());

    assert_eq!(
        record,
        AuditRecord {
            id: event.id,
            at_unix_us: AT,
            surface: "admin_api".to_owned(),
            subject: "ann".to_owned(),
            client_id: "ostrel-cli".to_owned(),
            ip: "10.0.0.1".to_owned(),
            action: "contract.pushed".to_owned(),
            target: "acme.orders.v1".to_owned(),
            details: vec![(
                "summary".to_owned(),
                "compatible with revision 2".to_owned()
            )],
            outcome: "accepted".to_owned(),
            trace_id: "4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
        }
    );
}

#[test]
fn an_event_without_actor_or_details_reads_as_a_record_with_empty_parts() {
    let record = AuditRecord::from(AuditEvent {
        id: "e1".to_owned(),
        at_unix_us: 7,
        action: "node.started".to_owned(),
        outcome: "accepted".to_owned(),
        ..AuditEvent::default()
    });

    assert_eq!(record.surface, "");
    assert_eq!(record.subject, "");
    assert_eq!(record.client_id, "");
    assert_eq!(record.ip, "");
    assert_eq!(record.details, Vec::<(String, String)>::new());
    assert_eq!(record.id, "e1");
}
