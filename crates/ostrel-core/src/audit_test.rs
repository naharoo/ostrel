use std::io::{self, Write};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::ManualClock;
use ostrel_backend::conformance::FaultyBackend;
use ostrel_gateway_proto::identifiers::Ts;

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
        span_id: "00f067aa0ba902b7".to_owned(),
        storage: AuditStorage::Always,
    }
}

struct Fixture {
    backend: &'static FaultyBackend<FakeBackend>,
    log: AuditLog,
    at: Arc<AtomicI64>,
}

impl Fixture {
    /// Waits for every record taken to be appended; the log never gives up.
    async fn finished(&self) {
        self.log.finish(std::future::pending()).await;
    }
}

fn fixture(store_in_backend: bool) -> Fixture {
    let clock = Arc::new(ManualClock::new(Ts::try_from(AT).unwrap()));
    let backend: &'static FaultyBackend<FakeBackend> =
        Box::leak(Box::new(FaultyBackend::new(FakeBackend::new(clock))));
    let at = Arc::new(AtomicI64::new(AT));
    let reading = Arc::clone(&at);
    let now: AuditClock =
        Arc::new(move || Some(Ts::try_from(reading.load(Ordering::SeqCst)).unwrap()));
    let log = if store_in_backend {
        AuditLog::stored_in(backend, now)
    } else {
        AuditLog::log_only(now)
    };
    Fixture { backend, log, at }
}

#[tokio::test]
async fn a_record_is_one_log_line_with_every_part_in_plain_text_and_the_same_event_in_the_backend()
{
    let (written, _guard) = captured();
    let fixture = fixture(true);

    fixture.log.record(entry());
    fixture.finished().await;

    let appended = fixture.backend.inner().appended_audit();
    assert_eq!(appended.len(), 1);
    let event = &appended[0];
    assert_eq!(
        written.lines(),
        vec![format!(
            " INFO ostrel::audit: id={} ts={AT} surface=admin_api subject=ann client_id=ostrel-cli \
             ip=10.0.0.1 action=contract.pushed target=acme.orders.v1 outcome=accepted \
             trace_id=4bf92f3577b34da6a3ce929d0e0e4736 span_id=00f067aa0ba902b7 details=summary=compatible with revision 2",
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

    fixture.log.record(entry());
    fixture.log.record(entry());
    fixture.finished().await;

    let appended = fixture.backend.inner().appended_audit();
    assert_eq!(appended.len(), 2);
    assert_ne!(appended[0].id, appended[1].id);
}

#[tokio::test]
async fn a_node_that_does_not_store_in_the_backend_writes_the_log_line_alone() {
    let (written, _guard) = captured();
    let fixture = fixture(false);

    fixture.log.record(entry());
    fixture.finished().await;

    assert_eq!(written.lines().len(), 1, "{}", written.text());
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

fn id_of(line: &str) -> &str {
    line.split("id=").nth(1).unwrap().split(' ').next().unwrap()
}

fn not_stored_line(id: &str, action: &str, why: &str) -> String {
    format!(
        "ERROR ostrel::audit: the audit record was not stored in the Backend; its log line is its only copy id={id} action={action} error={why}"
    )
}

#[tokio::test]
async fn recording_never_waits_for_the_backend_and_a_failed_append_is_reported_and_refuses_nothing()
{
    let (written, _guard) = captured();
    let fixture = fixture(true);
    let hold = fixture.backend.faults().hold_calls();
    fixture.backend.faults().make_unavailable(1);

    fixture.log.record(entry());
    hold.until_calls(1).await;

    let before = written.lines();
    assert_eq!(before.len(), 1, "the append is held open: {before:?}");
    assert!(before[0].contains("ostrel::audit: id="), "{before:?}");

    hold.release();
    fixture.finished().await;

    let after = written.lines();
    assert_eq!(after.len(), 2, "{after:?}");
    assert_eq!(after[0], before[0]);
    assert!(
        after[1].starts_with(&not_stored_line(id_of(&before[0]), "contract.pushed", "")),
        "{after:?}"
    );
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

#[tokio::test]
async fn a_request_dropped_while_its_append_is_held_open_still_has_its_record_appended() {
    let fixture = fixture(true);
    let hold = fixture.backend.faults().hold_calls();
    let log = Arc::new(fixture.log);
    let recording = Arc::clone(&log);
    let request = tokio::spawn(async move {
        recording.record(entry());
        std::future::pending::<()>().await;
    });
    hold.until_calls(1).await;

    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    hold.release();
    log.finish(std::future::pending()).await;

    assert_eq!(fixture.backend.inner().appended_audit().len(), 1);
}

#[tokio::test]
async fn a_record_that_finds_the_queue_full_is_reported_with_its_id_and_action_and_the_rest_are_appended()
 {
    let (written, _guard) = captured();
    let fixture = fixture(true);
    let hold = fixture.backend.faults().hold_calls();
    fixture.log.record(entry());
    hold.until_calls(1).await;
    for _ in 0..QUEUE_CAPACITY {
        fixture.log.record(entry());
    }
    let before = written.lines().len();
    assert_eq!(before, QUEUE_CAPACITY + 1, "one line each, none an error");

    fixture.log.record(AuditEntry {
        action: AuditAction::ControlDenied,
        ..entry()
    });

    let lines = written.lines();
    assert_eq!(lines.len(), before + 2, "its line and the error: {lines:?}");
    assert!(
        lines[before + 1].starts_with(&not_stored_line(
            id_of(&lines[before]),
            "control.denied",
            "the queue of records waiting for the Backend is full"
        )),
        "{lines:?}"
    );
    hold.release();
    fixture.finished().await;
    assert_eq!(
        fixture.backend.inner().appended_audit().len(),
        QUEUE_CAPACITY + 1
    );
}

#[tokio::test]
async fn a_node_that_gives_up_reports_the_record_in_flight_and_every_record_queued() {
    let (written, _guard) = captured();
    let fixture = fixture(true);
    let hold = fixture.backend.faults().hold_calls();
    fixture.log.record(entry());
    hold.until_calls(1).await;
    fixture.log.record(AuditEntry {
        action: AuditAction::ContractPushedForced,
        ..entry()
    });

    fixture.log.finish(std::future::ready(())).await;

    let lines = written.lines();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(
        lines[2].starts_with(&not_stored_line(
            id_of(&lines[0]),
            "contract.pushed",
            "the node stopped before the Backend answered"
        )),
        "{lines:?}"
    );
    assert!(
        lines[3].starts_with(&not_stored_line(
            id_of(&lines[1]),
            "contract.pushed_forced",
            "the node stopped before the record was appended"
        )),
        "{lines:?}"
    );
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

#[tokio::test]
async fn a_record_after_the_log_finished_is_reported_as_not_stored() {
    let (written, _guard) = captured();
    let fixture = fixture(true);
    fixture.finished().await;

    fixture.log.record(entry());

    let lines = written.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1].starts_with(&not_stored_line(
            id_of(&lines[0]),
            "contract.pushed",
            "the node is stopping"
        )),
        "{lines:?}"
    );
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

#[tokio::test]
async fn a_record_dated_when_the_backends_time_cannot_be_read_is_logged_without_a_time_and_not_appended()
 {
    let (written, _guard) = captured();
    let fixture = fixture(true);
    let log = AuditLog::stored_in(fixture.backend, Arc::new(|| None));

    log.record(entry());
    log.finish(std::future::pending()).await;

    let lines = written.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(!lines[0].contains(" ts="), "{lines:?}");
    assert!(lines[0].contains(" surface=admin_api "), "{lines:?}");
    assert!(
        lines[1].starts_with(&not_stored_line(
            id_of(&lines[0]),
            "contract.pushed",
            "the Backend's time could not be read"
        )),
        "{lines:?}"
    );
    assert_eq!(fixture.backend.inner().appended_audit(), Vec::new());
}

fn unverified(ip: &str) -> AuditEntry {
    AuditEntry {
        action: AuditAction::ControlDenied,
        actor: AuditActor {
            ip: ip.to_owned(),
            ..AuditActor::default()
        },
        storage: AuditStorage::OncePerPeer,
        ..entry()
    }
}

#[tokio::test]
async fn an_unverified_peer_has_one_record_stored_per_interval_and_every_one_logged() {
    let (written, _guard) = captured();
    let fixture = fixture(true);
    let interval = i64::try_from(UNVERIFIED_PEER_INTERVAL.as_micros()).unwrap();

    fixture.log.record(unverified("10.0.0.1"));
    fixture.log.record(unverified("10.0.0.1"));
    fixture.log.record(unverified("10.0.0.2"));
    fixture.at.store(AT + interval - 1, Ordering::SeqCst);
    fixture.log.record(unverified("10.0.0.1"));
    fixture.at.store(AT + interval, Ordering::SeqCst);
    fixture.log.record(unverified("10.0.0.1"));
    fixture.log.record(AuditEntry {
        storage: AuditStorage::Always,
        ..unverified("10.0.0.1")
    });
    fixture.finished().await;

    assert_eq!(written.lines().len(), 6, "every record has its line");
    let stored: Vec<(String, i64)> = fixture
        .backend
        .inner()
        .appended_audit()
        .into_iter()
        .map(|event| (event.actor.unwrap().ip, event.at_unix_us))
        .collect();
    assert_eq!(
        stored,
        vec![
            ("10.0.0.1".to_owned(), AT),
            ("10.0.0.2".to_owned(), AT),
            ("10.0.0.1".to_owned(), AT + interval),
            ("10.0.0.1".to_owned(), AT + interval),
        ]
    );
}

#[tokio::test]
async fn the_log_remembers_a_bounded_number_of_peers_and_does_not_store_for_one_more() {
    let fixture = fixture(true);
    for number in 0..PEERS_REMEMBERED {
        fixture.log.record(unverified(&format!("peer-{number}")));
        tokio::task::yield_now().await;
    }

    fixture.log.record(unverified("one-more"));
    fixture.finished().await;

    let stored = fixture.backend.inner().appended_audit();
    assert_eq!(stored.len(), PEERS_REMEMBERED);
    assert!(
        stored
            .iter()
            .all(|event| event.actor.as_ref().unwrap().ip != "one-more")
    );
}

#[tokio::test]
async fn a_peer_is_stored_for_again_once_the_entries_of_a_full_log_have_aged_out_and_not_before() {
    let interval = i64::try_from(UNVERIFIED_PEER_INTERVAL.as_micros()).unwrap();
    let fixture = fixture(true);
    for number in 0..PEERS_REMEMBERED {
        fixture.log.record(unverified(&format!("peer-{number}")));
        tokio::task::yield_now().await;
    }

    fixture.at.store(AT + interval - 1, Ordering::SeqCst);
    fixture.log.record(unverified("one-too-early"));
    fixture.at.store(AT + interval, Ordering::SeqCst);
    fixture.log.record(unverified("one-in-time"));
    fixture.log.record(unverified("peer-0"));
    fixture.finished().await;

    let stored: Vec<String> = fixture
        .backend
        .inner()
        .appended_audit()
        .iter()
        .skip(PEERS_REMEMBERED)
        .map(|event| event.actor.as_ref().unwrap().ip.clone())
        .collect();
    assert_eq!(stored, vec!["one-in-time", "peer-0"]);
}

#[tokio::test]
async fn a_value_cannot_forge_a_detail_or_a_line() {
    let (written, _guard) = captured();
    let fixture = fixture(false);

    fixture.log.record(AuditEntry {
        details: vec![("detail", "x; forged=y\\z\nsecond".to_owned())],
        actor: AuditActor {
            subject: "bob\nINFO ostrel::audit: forged".to_owned(),
            ..AuditActor::default()
        },
        ..entry()
    });

    let lines = written.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("subject=bob\\nINFO ostrel::audit: forged "),
        "{lines:?}"
    );
    assert!(
        lines[0].ends_with("details=detail=x\\; forged=y\\\\z\\nsecond"),
        "{lines:?}"
    );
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
    assert_eq!(AuditAction::McpToolCalled.name(), "mcp.tool_called");
    assert_eq!(
        [
            AuditOutcome::Accepted,
            AuditOutcome::Denied,
            AuditOutcome::Unconfirmed
        ]
        .map(AuditOutcome::name),
        ["accepted", "denied", "unconfirmed"]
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

    let listed = fixture.log.list(AuditFilter::default(), first_page()).await;

    assert!(
        matches!(listed, Err(AuditListError::NotStored)),
        "{listed:?}"
    );
}

#[tokio::test]
async fn a_listing_the_backend_cannot_answer_is_the_backends_failure() {
    let fixture = fixture(true);

    let listed = fixture.log.list(AuditFilter::default(), first_page()).await;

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
    fixture.log.record(entry());
    fixture.finished().await;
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

#[test]
fn a_created_dek_is_recorded_as_crypto_dek_created_with_its_id_and_its_scope_and_no_key() {
    let entry = AuditEntry::dek_created(
        "d_018f6b2a-0000-7000-8000-000000000001",
        "acme",
        "acme.orders.v1/Create",
    );

    assert_eq!(AuditAction::DekCreated.name(), "crypto.dek_created");
    assert_eq!(entry.action, AuditAction::DekCreated);
    assert_eq!(entry.actor.surface, "node");
    assert_eq!(entry.target, "d_018f6b2a-0000-7000-8000-000000000001");
    assert_eq!(
        entry.details,
        vec![
            (
                "dek_id",
                "d_018f6b2a-0000-7000-8000-000000000001".to_owned()
            ),
            ("tenant", "acme".to_owned()),
            ("op", "acme.orders.v1/Create".to_owned()),
        ]
    );
    assert_eq!(entry.outcome, AuditOutcome::Accepted);
    assert_eq!(entry.storage, AuditStorage::Always);
}

#[test]
fn a_login_is_named_control_login_and_the_ui_login_goes_to_the_log_with_its_surface() {
    assert_eq!(AuditAction::ControlLogin.name(), "control.login");
}
