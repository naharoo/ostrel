use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{RevisionNumber, Seq};
use ostrel_backend::{BackendError, ManualClock};
use ostrel_gateway_proto::identifiers::ContractPackage;
use ostrel_values::Ts;
use prost_reflect::DescriptorPool;

use super::*;
use crate::contract_descriptor::test_support::{op, package, pool_of};
use crate::pipeline::test_support::{V1, V1_ADDITIVE, orders_set, rules, rules_of};
use crate::test_backend::{FakeBackend, revision_write};

const POLL: Duration = Duration::from_secs(10);
const A_MILLISECOND: Duration = Duration::from_millis(1);

/// The clock the follower of a test polls by: it stands still until the test moves it.
fn a_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    ))
}

/// Lets spawned tasks run until the follower waits on `clock` for its next poll.
async fn until_waiting_for_the_poll(clock: &ManualClock) {
    until(|| clock.sleepers() == 1).await;
}

fn revision(number: u32) -> RevisionNumber {
    RevisionNumber::try_from(number).unwrap()
}

fn shared_package(name: &str) -> ContractPackage {
    name.parse().unwrap()
}

/// A contract `package` (`acme.<name>.v1`) whose `Charge` request embeds `acme.common.v1.Money`, declared with
/// `money_fields`.
fn contract_with_money(name: &str, money_fields: &str) -> Vec<u8> {
    pool_of(&[
        (
            "acme/common/v1/money.proto",
            &format!("syntax = \"proto3\";\npackage acme.common.v1;\nmessage Money {{ {money_fields} }}"),
        ),
        (
            &format!("acme/{name}/v1/{name}.proto"),
            &format!(
                "syntax = \"proto3\";\npackage acme.{name}.v1;\nimport \"acme/common/v1/money.proto\";\n\
                 service Payments {{ rpc Charge(acme.common.v1.Money) returns (acme.common.v1.Money); }}"
            ),
        ),
    ])
    .encode_to_vec()
}

fn money_fields(pool: &DescriptorPool) -> Vec<String> {
    pool.get_message_by_name("acme.common.v1.Money")
        .unwrap()
        .fields()
        .map(|field| field.name().to_owned())
        .collect()
}

/// Lets spawned tasks run without moving the paused clock, until `done` holds.
async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the condition never held");
}

#[tokio::test]
async fn a_new_node_knows_no_contract_at_sequence_zero() {
    let revisions = LatestRevisions::new(rules());

    assert_eq!(
        (
            revisions.seq(),
            revisions.contract(&package()).is_none(),
            revisions.invalid_op_count()
        ),
        (Seq::ZERO, true, 0)
    );
}

#[tokio::test]
async fn sync_loads_the_latest_revision_of_every_contract() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());

    let synced = revisions.sync(&backend).await.unwrap();
    let latest = revisions.contract(&package()).unwrap();

    assert_eq!(
        (
            synced,
            revisions.seq(),
            latest.meta().revision,
            latest
                .ops()
                .map(|op| op.id().to_string())
                .collect::<Vec<_>>()
        ),
        (
            Synced {
                seq: Seq::from(2),
                failed: vec![],
            },
            Seq::from(2),
            revision(2),
            vec![
                "acme.orders.v1.Orders/Create".to_owned(),
                "acme.orders.v1.Orders/Cancel".to_owned(),
            ]
        )
    );
}

#[tokio::test]
async fn the_latest_revisions_are_listed_in_package_order_whatever_the_order_they_were_pushed_in() {
    let backend = FakeBackend::new();
    let shipping = shared_package("acme.shipping.v1");
    let billing = shared_package("acme.billing.v1");
    backend.store(revision_write(
        &shipping,
        &contract_with_money("shipping", "int64 units = 1;"),
    ));
    backend.store(revision_write(
        &billing,
        &contract_with_money("billing", "int64 units = 1;"),
    ));
    let revisions = LatestRevisions::new(rules());
    assert!(revisions.contracts().is_empty());

    revisions.sync(&backend).await.unwrap();

    let packages: Vec<String> = revisions
        .contracts()
        .iter()
        .map(|loaded| loaded.meta().package.to_string())
        .collect();
    assert_eq!(packages, ["acme.billing.v1", "acme.shipping.v1"]);
}

#[tokio::test]
async fn each_revision_has_its_own_descriptor_pool() {
    let backend = FakeBackend::new();
    let billing = shared_package("acme.billing.v1");
    let shipping = shared_package("acme.shipping.v1");
    backend.store(revision_write(
        &billing,
        &contract_with_money("billing", "int64 units = 1;"),
    ));
    backend.store(revision_write(
        &shipping,
        &contract_with_money("shipping", "int64 units = 1; string currency = 2;"),
    ));
    let revisions = LatestRevisions::new(rules());

    revisions.sync(&backend).await.unwrap();

    assert_eq!(
        (
            money_fields(revisions.contract(&billing).unwrap().pool()),
            money_fields(revisions.contract(&shipping).unwrap().pool()),
        ),
        (
            vec!["units".to_owned()],
            vec!["units".to_owned(), "currency".to_owned()]
        )
    );
}

#[tokio::test]
async fn sync_fetches_only_the_changes_after_the_sequence_it_has_seen() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    let before = revisions.contract(&package()).unwrap();

    backend.store(revision_write(
        &shared_package("acme.billing.v1"),
        &contract_with_money("billing", "int64 units = 1;"),
    ));
    revisions.sync(&backend).await.unwrap();

    assert_eq!(
        (
            Arc::ptr_eq(&before, &revisions.contract(&package()).unwrap()),
            revisions
                .contract(&shared_package("acme.billing.v1"))
                .is_some(),
            revisions.seq()
        ),
        (true, true, Seq::from(2))
    );
}

#[tokio::test]
async fn a_deleted_contract_is_dropped() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    backend.delete(&package());
    revisions.sync(&backend).await.unwrap();

    assert_eq!(
        (revisions.contract(&package()).is_none(), revisions.seq()),
        (true, Seq::from(2))
    );
}

#[tokio::test]
async fn a_backend_behind_the_seen_sequence_replaces_everything_known() {
    let first = FakeBackend::new();
    first.store(revision_write(&package(), &orders_set(V1)));
    first.store(revision_write(
        &shared_package("acme.billing.v1"),
        &contract_with_money("billing", "int64 units = 1;"),
    ));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&first).await.unwrap();
    let failed_over = FakeBackend::new();
    failed_over.store(revision_write(&package(), &orders_set(V1)));

    revisions.sync(&failed_over).await.unwrap();

    assert_eq!(
        (
            revisions.contract(&package()).is_some(),
            revisions
                .contract(&shared_package("acme.billing.v1"))
                .is_none(),
            revisions.seq()
        ),
        (true, true, Seq::from(1))
    );
}

#[tokio::test]
async fn a_revision_that_fails_to_load_is_reported_and_its_contract_left_out() {
    let backend = FakeBackend::new();
    let mut write = revision_write(&package(), &orders_set(V1));
    write.descriptor_set = bytes::Bytes::from_static(b"garbage");
    backend.store(write);
    let revisions = LatestRevisions::new(rules());

    let synced = revisions.sync(&backend).await.unwrap();

    assert_eq!(
        (
            synced
                .failed
                .iter()
                .map(|failed| failed.package.clone())
                .collect::<Vec<_>>(),
            revisions.contract(&package()).is_none(),
            revisions.seq()
        ),
        (vec![package()], true, Seq::from(1))
    );
}

#[tokio::test]
async fn invalid_ops_are_counted_across_contracts() {
    let config = ostrel_config::ClusterConfig::from_yaml(&format!(
        "{}caps:\n  max_timeout: 1m\n",
        crate::pipeline::test_support::CLUSTER_YAML
    ))
    .unwrap();
    let slow = r#"
message M {}
service Orders { rpc Slow(M) returns (M) { option (ostrel.op) = { timeout: "2m" }; } }
"#;
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(slow)));
    let revisions = LatestRevisions::new(rules_of(&config));

    revisions.sync(&backend).await.unwrap();

    assert_eq!(revisions.invalid_op_count(), 1);
}

#[tokio::test]
async fn a_sync_that_cannot_read_the_backend_changes_nothing() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.fail_contracts_reads(1);
    let revisions = LatestRevisions::new(rules());

    let result = revisions.sync(&backend).await;

    assert_eq!(
        (
            matches!(result, Err(BackendError::NotExecuted { .. })),
            revisions.seq(),
            revisions.contract(&package()).is_none()
        ),
        (true, Seq::ZERO, true)
    );
}

// Following the Backend.

#[tokio::test(start_paused = true)]
async fn following_loads_what_is_there_at_once() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });

    until(|| revisions.contract(&package()).is_some()).await;
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_notification_updates_the_node_before_the_next_poll() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;
    let started = tokio::time::Instant::now();

    backend.store(revision_write(&package(), &orders_set(V1)));

    until(|| revisions.contract(&package()).is_some()).await;
    assert_eq!(tokio::time::Instant::now(), started);
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn without_notifications_polling_updates_the_node_within_the_poll_interval() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.drop_notifications();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;

    backend.store(revision_write(&package(), &orders_set(V1)));
    until_waiting_for_the_poll(&clock).await;
    clock
        .advance(
            POLL.checked_sub(A_MILLISECOND)
                .expect("the interval is longer"),
        )
        .unwrap();
    let asleep_a_millisecond_short = clock.sleepers();
    clock.advance(A_MILLISECOND).unwrap();
    let asleep_at_the_interval = clock.sleepers();

    until(|| revisions.contract(&package()).is_some()).await;
    assert_eq!(
        (asleep_a_millisecond_short, asleep_at_the_interval),
        (1, 0),
        "the move wakes the wait of the poll when it reaches the interval, and not a millisecond before"
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_notification_does_not_move_the_next_poll() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL / 2).unwrap();

    backend.store(revision_write(&package(), &orders_set(V1)));
    until(|| backend.contracts_calls() == 2).await;
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL / 2).unwrap();
    let asleep_at_the_interval_of_the_first_poll = clock.sleepers();

    until(|| backend.contracts_calls() == 3).await;
    assert_eq!(
        asleep_at_the_interval_of_the_first_poll, 0,
        "the poll comes one interval after the previous poll, whatever notification was handled meanwhile"
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn following_survives_a_backend_that_fails_for_a_while() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.drop_notifications();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.fail_contracts_reads(2);
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });

    until(|| backend.contracts_calls() == 1).await;
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();
    until(|| backend.contracts_calls() == 2).await;
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();

    until(|| revisions.contract(&package()).is_some()).await;
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn following_without_a_subscription_relies_on_polling() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.refuse_subscriptions();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;

    backend.store(revision_write(&package(), &orders_set(V1)));
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();

    until(|| revisions.contract(&package()).is_some()).await;
    follower.abort();
}

/// What the log lines of a test say, kept in memory.
#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl LogBuffer {
    fn text(&self) -> String {
        String::from_utf8(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
        .expect("a log is text")
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn logging_to(log: &LogBuffer) -> tracing::subscriber::DefaultGuard {
    tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(log.clone())
            .with_ansi(false)
            .finish(),
    )
}

const RELYING_ON_POLLING: &str = "no contracts notifications; relying on polling";

#[tokio::test(start_paused = true)]
async fn a_refused_subscription_on_a_backend_that_publishes_notifications_is_warned_of() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.refuse_subscriptions();
    let log = LogBuffer::default();
    let _installed = logging_to(&log);
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });

    until(|| backend.contracts_calls() == 1).await;

    assert_eq!(backend.subscribe_calls(), 1);
    assert!(
        log.text().contains(RELYING_ON_POLLING),
        "the refusal is warned of: {}",
        log.text()
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn following_a_backend_that_publishes_nothing_never_subscribes_never_warns_and_polls() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.publishing_nothing();
    let log = LogBuffer::default();
    let _installed = logging_to(&log);
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;

    backend.store(revision_write(&package(), &orders_set(V1)));
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();
    until(|| revisions.contract(&package()).is_some()).await;

    assert_eq!(backend.subscribe_calls(), 0);
    assert!(
        !log.text().contains(RELYING_ON_POLLING),
        "a Backend configured without notifications is not a failure: {}",
        log.text()
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn when_notifications_end_polling_keeps_the_node_up_to_date() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;
    backend.end_subscriptions();
    until(|| backend.dropped_subscriptions() == 1).await;

    backend.store(revision_write(&package(), &orders_set(V1)));
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();

    until(|| revisions.contract(&package()).is_some()).await;
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_notification_the_node_has_already_seen_is_ignored() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let follower = tokio::spawn({
        let (backend, revisions, clock) = (
            Arc::clone(&backend),
            Arc::clone(&revisions),
            Arc::clone(&clock),
        );
        async move { revisions.follow(backend.as_ref(), &*clock, POLL).await }
    });
    until(|| backend.contracts_calls() == 1).await;

    backend.drop_notifications();
    backend.store(revision_write(&package(), &orders_set(V1)));
    revisions.sync(backend.as_ref()).await.unwrap();
    let calls_after_sync = backend.contracts_calls();
    backend.republish_latest_change();
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }

    assert_eq!(backend.contracts_calls(), calls_after_sync);
    follower.abort();
}

// Announcing that the node follows.

/// What the backend had seen when the announcement was made, and how often it was made.
#[derive(Default)]
struct Announcements {
    made: std::sync::atomic::AtomicU32,
    contracts_calls_at_the_first: std::sync::atomic::AtomicU32,
    subscribe_calls_at_the_first: std::sync::atomic::AtomicU32,
}

fn announcing_follower(
    backend: &Arc<FakeBackend>,
    clock: &Arc<ManualClock>,
    revisions: &Arc<LatestRevisions>,
    announcements: &Arc<Announcements>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn({
        let (backend, clock, revisions, announcements) = (
            Arc::clone(backend),
            Arc::clone(clock),
            Arc::clone(revisions),
            Arc::clone(announcements),
        );
        async move {
            let seen = Arc::clone(&backend);
            revisions
                .follow_announcing(backend.as_ref(), &*clock, POLL, move || {
                    let before = announcements
                        .made
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if before == 0 {
                        announcements
                            .contracts_calls_at_the_first
                            .store(seen.contracts_calls(), std::sync::atomic::Ordering::SeqCst);
                        announcements
                            .subscribe_calls_at_the_first
                            .store(seen.subscribe_calls(), std::sync::atomic::Ordering::SeqCst);
                    }
                })
                .await;
        }
    })
}

fn announced(announcements: &Announcements) -> u32 {
    announcements.made.load(std::sync::atomic::Ordering::SeqCst)
}

#[tokio::test(start_paused = true)]
async fn a_follower_announces_itself_only_once_its_subscription_is_taken() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    let subscription = backend.hold_subscriptions();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let announcements = Arc::new(Announcements::default());
    let follower = announcing_follower(&backend, &clock, &revisions, &announcements);
    until(|| backend.subscribe_calls() == 1).await;
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    let while_held = announced(&announcements);

    subscription.add_permits(1);
    until(|| announced(&announcements) == 1).await;
    backend.store(revision_write(&package(), &orders_set(V1)));

    until(|| revisions.contract(&package()).is_some()).await;
    assert_eq!(
        (
            while_held,
            announcements
                .subscribe_calls_at_the_first
                .load(std::sync::atomic::Ordering::SeqCst)
        ),
        (0, 1),
        "nothing is announced while the subscription is held, and a write after the announcement is delivered"
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_follower_announces_itself_only_once_its_first_sync_ran() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let announcements = Arc::new(Announcements::default());
    let follower = announcing_follower(&backend, &clock, &revisions, &announcements);

    until(|| announced(&announcements) == 1).await;

    assert_eq!(
        announcements
            .contracts_calls_at_the_first
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the first sync of the follower had read the Backend when it announced itself"
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_follower_without_a_subscription_announces_itself_after_its_first_sync() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.refuse_subscriptions();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let announcements = Arc::new(Announcements::default());
    let follower = announcing_follower(&backend, &clock, &revisions, &announcements);

    until(|| announced(&announcements) == 1).await;

    assert_eq!(
        announcements
            .contracts_calls_at_the_first
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_follower_of_a_backend_that_publishes_nothing_announces_itself_after_its_first_sync() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.publishing_nothing();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let announcements = Arc::new(Announcements::default());
    let follower = announcing_follower(&backend, &clock, &revisions, &announcements);

    until(|| announced(&announcements) == 1).await;

    assert_eq!(
        (
            announcements
                .contracts_calls_at_the_first
                .load(std::sync::atomic::Ordering::SeqCst),
            announcements
                .subscribe_calls_at_the_first
                .load(std::sync::atomic::Ordering::SeqCst),
        ),
        (1, 0),
        "the node of a polling-only Backend is announced ready after its first sync, with no subscription"
    );
    follower.abort();
}

#[tokio::test(start_paused = true)]
async fn a_follower_announces_itself_once_however_many_syncs_follow() {
    let backend = Arc::new(FakeBackend::new());
    let clock = a_clock();
    backend.drop_notifications();
    let revisions = Arc::new(LatestRevisions::new(rules()));
    let announcements = Arc::new(Announcements::default());
    let follower = announcing_follower(&backend, &clock, &revisions, &announcements);
    until(|| announced(&announcements) == 1).await;

    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();
    until(|| backend.contracts_calls() == 2).await;
    until_waiting_for_the_poll(&clock).await;
    clock.advance(POLL).unwrap();
    until(|| backend.contracts_calls() == 3).await;

    assert_eq!(announced(&announcements), 1);
    follower.abort();
}

// The revision a call snapshotted.

#[tokio::test]
async fn a_call_on_the_latest_revision_gets_the_loaded_latest_revision() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let for_call = revisions
        .revision_for_call(&backend, &package(), revision(1))
        .await
        .unwrap()
        .unwrap();

    assert!(Arc::ptr_eq(
        &for_call,
        &revisions.contract(&package()).unwrap()
    ));
}

#[tokio::test]
async fn a_call_on_an_older_revision_still_stored_gets_that_revision() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let for_call = revisions
        .revision_for_call(&backend, &package(), revision(1))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        (
            for_call.meta().revision,
            for_call.op(&op("acme.orders.v1.Orders/Cancel")).is_none()
        ),
        (revision(1), true)
    );
}

#[tokio::test]
async fn an_older_revision_is_loaded_once() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let first = revisions
        .revision_for_call(&backend, &package(), revision(1))
        .await
        .unwrap()
        .unwrap();
    let second = revisions
        .revision_for_call(&backend, &package(), revision(1))
        .await
        .unwrap()
        .unwrap();

    assert!(Arc::ptr_eq(&first, &second));
}

#[tokio::test]
async fn a_call_on_a_revision_that_is_gone_gets_the_latest_revision_of_its_contract() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let for_call = revisions
        .revision_for_call(&backend, &package(), revision(7))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(for_call.meta().revision, revision(1));
}

#[tokio::test]
async fn a_call_on_an_older_revision_that_does_not_load_gets_the_latest_revision() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    backend.corrupt(&package(), revision(1));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let for_call = revisions
        .revision_for_call(&backend, &package(), revision(1))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(for_call.meta().revision, revision(2));
}

// The revision a call was admitted under, and no other.

#[tokio::test]
async fn an_admitted_revision_that_is_the_latest_is_the_loaded_latest_and_costs_no_read() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let admitted = revisions
        .admitted_revision(&backend, &package(), revision(1))
        .await
        .unwrap()
        .unwrap();

    assert!(Arc::ptr_eq(
        &admitted,
        &revisions.contract(&package()).unwrap()
    ));
    assert_eq!(backend.revision_reads(), 0);
}

#[tokio::test]
async fn an_admitted_older_revision_is_that_revision_and_is_read_once() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let mut numbers = Vec::new();
    for _call in 0..3 {
        numbers.push(
            revisions
                .admitted_revision(&backend, &package(), revision(1))
                .await
                .unwrap()
                .map(|loaded| loaded.meta().revision),
        );
    }

    assert_eq!(numbers, vec![Some(revision(1)); 3]);
    assert_eq!(backend.revision_reads(), 1);
}

#[tokio::test]
async fn an_admitted_revision_the_backend_no_longer_has_is_unreadable_and_read_once() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    backend.forget(&package(), revision(1));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let mut answers = Vec::new();
    for _call in 0..3 {
        answers.push(
            revisions
                .admitted_revision(&backend, &package(), revision(1))
                .await
                .unwrap()
                .map(|loaded| loaded.meta().revision),
        );
    }

    assert_eq!(answers, vec![None; 3], "never the latest, revision 2");
    assert_eq!(backend.revision_reads(), 1);
    assert_eq!(revisions.older_revision_count(), 1);
}

#[tokio::test]
async fn an_admitted_revision_that_does_not_load_is_unreadable_and_read_once() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    backend.corrupt(&package(), revision(1));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    let mut answers = Vec::new();
    for _call in 0..3 {
        answers.push(
            revisions
                .admitted_revision(&backend, &package(), revision(1))
                .await
                .unwrap()
                .map(|loaded| loaded.meta().revision),
        );
    }

    assert_eq!(answers, vec![None; 3]);
    assert_eq!(backend.revision_reads(), 1);
}

#[tokio::test]
async fn an_admitted_revision_the_backend_failed_to_read_is_an_error_and_is_read_again() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    backend.fail_revision_reads(1);

    let failed = revisions
        .admitted_revision(&backend, &package(), revision(1))
        .await;
    let again = revisions
        .admitted_revision(&backend, &package(), revision(1))
        .await
        .unwrap();

    assert!(failed.is_err());
    assert_eq!(
        again.map(|loaded| loaded.meta().revision),
        Some(revision(1))
    );
    assert_eq!(backend.revision_reads(), 2);
}

#[tokio::test]
async fn an_admitted_revision_of_a_contract_the_node_does_not_hold_is_unreadable_and_costs_no_read()
{
    let backend = FakeBackend::new();
    let revisions = LatestRevisions::new(rules());

    assert!(
        revisions
            .admitted_revision(&backend, &package(), revision(1))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(backend.revision_reads(), 0);
}

#[tokio::test]
async fn a_call_on_a_revision_that_is_gone_is_read_once_though_it_is_served_by_the_latest() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    backend.forget(&package(), revision(1));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();

    for _call in 0..3 {
        let served = revisions
            .revision_for_call(&backend, &package(), revision(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(served.meta().revision, revision(2));
    }

    assert_eq!(backend.revision_reads(), 1);
}

#[tokio::test]
async fn a_deleted_contract_drops_the_unreadable_revisions_it_remembered() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    backend.forget(&package(), revision(1));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    revisions
        .admitted_revision(&backend, &package(), revision(1))
        .await
        .unwrap();
    assert_eq!(revisions.older_revision_count(), 1);

    backend.delete(&package());
    revisions.sync(&backend).await.unwrap();

    assert_eq!(revisions.older_revision_count(), 0);
}

#[tokio::test]
async fn a_deleted_contract_drops_the_older_revisions_loaded_for_its_calls() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    revisions
        .revision_for_call(&backend, &package(), revision(1))
        .await
        .unwrap();
    let loaded_before = revisions.older_revision_count();

    backend.delete(&package());
    revisions.sync(&backend).await.unwrap();

    assert_eq!((loaded_before, revisions.older_revision_count()), (1, 0));
}

#[tokio::test]
async fn a_call_on_a_contract_the_node_does_not_know_gets_nothing() {
    let backend = FakeBackend::new();
    let revisions = LatestRevisions::new(rules());

    assert_eq!(
        revisions
            .revision_for_call(&backend, &package(), revision(1))
            .await
            .unwrap()
            .map(|loaded| loaded.meta().revision),
        None
    );
}

/// Lets the read the test started begin, which a held Backend read does before it answers.
async fn until_a_revision_read_began(backend: &FakeBackend, reads: u32) {
    for _ in 0..10_000 {
        if backend.revision_reads() >= reads {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the node never read the revision {reads} times");
}

#[tokio::test]
async fn a_revision_read_while_its_contract_is_deleted_is_not_remembered_when_the_read_answers() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    let gate = backend.hold_revision_reads();

    let contract = package();

    let (served, ()) = tokio::join!(
        revisions.admitted_revision(&backend, &contract, revision(1)),
        async {
            until_a_revision_read_began(&backend, 1).await;
            backend.delete(&contract);
            revisions.sync(&backend).await.unwrap();
            gate.add_permits(1);
        }
    );

    assert_eq!(
        served.unwrap().map(|revision| revision.meta().revision),
        Some(revision(1)),
        "the call that read it is served what it read"
    );
    assert_eq!(
        revisions.older_revision_count(),
        0,
        "the delete forgot the contract's revisions and the late answer did not bring one back"
    );
}

#[tokio::test]
async fn a_revision_read_while_a_backend_behind_the_seen_sequence_replaces_everything_is_not_remembered()
 {
    let first = FakeBackend::new();
    first.store(revision_write(&package(), &orders_set(V1)));
    first.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&first).await.unwrap();
    let failed_over = FakeBackend::new();
    failed_over.store(revision_write(&package(), &orders_set(V1)));
    let gate = first.hold_revision_reads();

    let contract = package();

    let (served, ()) = tokio::join!(
        revisions.admitted_revision(&first, &contract, revision(1)),
        async {
            until_a_revision_read_began(&first, 1).await;
            revisions.sync(&failed_over).await.unwrap();
            gate.add_permits(1);
        }
    );

    assert!(served.unwrap().is_some());
    assert_eq!(revisions.older_revision_count(), 0);
}

#[tokio::test]
async fn a_revision_read_that_no_delete_overtakes_is_remembered_and_read_once() {
    let backend = FakeBackend::new();
    backend.store(revision_write(&package(), &orders_set(V1)));
    backend.store(revision_write(&package(), &orders_set(V1_ADDITIVE)));
    let revisions = LatestRevisions::new(rules());
    revisions.sync(&backend).await.unwrap();
    let gate = backend.hold_revision_reads();
    gate.add_permits(2);

    for _call in 0..2 {
        revisions
            .admitted_revision(&backend, &package(), revision(1))
            .await
            .unwrap();
    }

    assert_eq!(revisions.older_revision_count(), 1);
    assert_eq!(backend.revision_reads(), 1);
}

fn forwarding_contract(forward_cancel: bool) -> String {
    format!(
        "message M {{}}\nservice Orders {{\n  rpc Create(M) returns (M) {{ option (ostrel.op) = {{ forward_token: true }}; }}\n  rpc Cancel(M) returns (M) {{ option (ostrel.op) = {{ forward_token: {forward_cancel} }}; }}\n  rpc Plain(M) returns (M) {{}}\n}}\n"
    )
}

#[tokio::test]
async fn the_ops_that_forward_a_token_are_listed_where_the_cluster_has_no_encryption_provider() {
    let backend = FakeBackend::new();
    backend.store(revision_write(
        &package(),
        &orders_set(&forwarding_contract(true)),
    ));
    let revisions = LatestRevisions::new(rules());

    revisions.sync(&backend).await.unwrap();

    assert_eq!(
        revisions.unencrypted_token_forwarders(),
        [
            op("acme.orders.v1.Orders/Create"),
            op("acme.orders.v1.Orders/Cancel")
        ]
    );
}

#[tokio::test]
async fn an_op_that_forwards_no_token_is_not_listed() {
    let backend = FakeBackend::new();
    backend.store(revision_write(
        &package(),
        &orders_set(&forwarding_contract(false)),
    ));
    let revisions = LatestRevisions::new(rules());

    revisions.sync(&backend).await.unwrap();

    assert_eq!(
        revisions.unencrypted_token_forwarders(),
        [op("acme.orders.v1.Orders/Create")]
    );
}

#[tokio::test]
async fn no_op_is_listed_where_the_cluster_has_an_encryption_provider() {
    let backend = FakeBackend::new();
    backend.store(revision_write(
        &package(),
        &orders_set(&forwarding_contract(true)),
    ));
    let revisions = LatestRevisions::new(crate::pipeline::test_support::encrypting_rules_of(
        &crate::pipeline::test_support::config(),
    ));

    revisions.sync(&backend).await.unwrap();

    assert_eq!(revisions.unencrypted_token_forwarders(), Vec::<OpId>::new());
    assert_eq!(
        revisions
            .contract(&package())
            .map(|loaded| loaded.ops().count()),
        Some(3),
        "the contract loaded, so the empty answer is the provider's"
    );
}
