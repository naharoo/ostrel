//! What a Backend call costs: the messages it sends on the wire, counted by a tap between the node and a real
//! server, and the work its functions do, counted by the server inside a transaction that is rolled back.

mod tap;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use crate::admission::START;
use crate::contention::{OP, Rig, registration, rig};
use crate::queues::{admitted, claiming, queued};
use crate::support::{self, NEWEST, Running, Variant};
use ostrel_backend::types::{CallStatus, Channel};
use ostrel_backend::{Backend, BoxError, LAYOUT_VERSION, ManualClock};
use ostrel_backend_postgres::{PostgresBackend, PostgresSettings, SchemaName};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::{NodeId, Ts};
use postgres_types::Type;
use tap::Tap;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// A node whose one connection to a fresh server goes through a tap.
struct Tapped {
    _running: Running,
    tap: Tap,
    backend: PostgresBackend,
}

async fn tapped() -> Result<Tapped, BoxError> {
    tapped_as(false).await
}

async fn tapped_as(listening: bool) -> Result<Tapped, BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let tap = Tap::start(running.node_address()?).await?;
    let schema = format!("costs_{}", uuid::Uuid::now_v7().simple());
    let settings = PostgresSettings::new(
        &running.node_url_through(&tap.address())?,
        None,
        SchemaName::new(&schema)?,
        NonZeroU32::MIN,
        COMMAND_TIMEOUT,
    )?;
    let settings = if listening {
        settings.with_listen_connections(NonZeroU32::MIN)?
    } else {
        settings.without_notifications()
    };
    let clock = Arc::new(ManualClock::new(Ts::try_from(START)?));
    let backend = PostgresBackend::connect_with_clock(settings, clock).await?;
    backend.migrate(LAYOUT_VERSION).await?;
    Ok(Tapped {
        _running: running,
        tap,
        backend,
    })
}

#[tokio::test]
async fn a_mutating_call_sends_two_simple_queries_and_one_sync() -> Result<(), BoxError> {
    let node = tapped().await?;
    let sampler = NodeId::generate();
    node.backend.release_sampler(&sampler).await?;

    let before = node.tap.sent();
    node.backend.release_sampler(&sampler).await?;
    let sent = node.tap.sent().since(before);

    assert_eq!(
        (sent.simple_queries, sent.syncs),
        (2, 1),
        "the framing that opens the transaction, the function call, the commit: {sent:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_read_sends_two_simple_queries_and_one_sync() -> Result<(), BoxError> {
    let node = tapped().await?;
    node.backend.cluster_counts().await?;

    let before = node.tap.sent();
    node.backend.cluster_counts().await?;
    let sent = node.tap.sent().since(before);

    assert_eq!(
        (sent.simple_queries, sent.syncs),
        (2, 1),
        "the framing that opens the transaction, the function call, the commit: {sent:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_function_is_parsed_once_per_session_however_often_it_is_called() -> Result<(), BoxError>
{
    let node = tapped().await?;
    let sampler = NodeId::generate();

    let before = node.tap.sent();
    node.backend.release_sampler(&sampler).await?;
    node.backend.release_sampler(&sampler).await?;
    node.backend.cluster_counts().await?;
    node.backend.cluster_counts().await?;
    let sent = node.tap.sent().since(before);

    assert_eq!(
        sent.parses, 2,
        "one parse for each of the two functions called twice: {sent:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_notice_of_the_listen_self_test_opens_its_transaction_in_one_message()
-> Result<(), BoxError> {
    let running = support::start(Variant::Plain, NEWEST).await?;
    let tap = Tap::start(running.node_address()?).await?;
    let settings = PostgresSettings::new(
        &running.node_url_through(&tap.address())?,
        None,
        SchemaName::new(&format!("costs_{}", uuid::Uuid::now_v7().simple()))?,
        NonZeroU32::MIN,
        COMMAND_TIMEOUT,
    )?
    .with_listen_connections(NonZeroU32::MIN)?;

    let _backend = PostgresBackend::connect(settings).await?;

    let queries = tap.queries();
    let separate: Vec<&String> = queries
        .iter()
        .filter(|query| query.starts_with("START TRANSACTION") || query.starts_with("SET LOCAL"))
        .collect();
    let framed: Vec<&String> = queries
        .iter()
        .filter(|query| query.starts_with("BEGIN"))
        .collect();
    assert!(
        separate.is_empty(),
        "the self-test's notice opens its transaction with messages of their own: {queries:?}"
    );
    assert_eq!(
        framed.len(),
        1,
        "the self-test's notice is the only transaction the start opens: {queries:?}"
    );
    assert!(
        framed[0].starts_with(
            "BEGIN ISOLATION LEVEL READ COMMITTED; SET LOCAL statement_timeout = 60000"
        ),
        "{}",
        framed[0]
    );
    Ok(())
}

/// How many rows of the calls table `statements`, run in a transaction that is rolled back, read.
async fn call_rows_read_by(rig: &Rig, statements: &str) -> Result<i64, BoxError> {
    let gate = rig.gate().await?;
    gate.client.batch_execute(statements).await?;
    let rows = gate
        .client
        .query_typed(
            "SELECT coalesce(sum(seq_tup_read + idx_tup_fetch), 0)::bigint \
             FROM pg_stat_xact_user_tables WHERE schemaname = $1 AND relname = 'calls'",
            &[(&rig.schema, Type::TEXT)],
        )
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    Ok(rows.first().ok_or("no row")?.get::<_, i64>(0))
}

/// How many function calls `statements`, run in a transaction that is rolled back, made, and how many of them
/// were of `function`.
async fn function_calls_of(
    rig: &Rig,
    statements: &str,
    function: &str,
) -> Result<(i64, i64), BoxError> {
    let gate = rig.gate().await?;
    gate.client
        .batch_execute(&format!("SET LOCAL track_functions = 'all'; {statements}"))
        .await?;
    let rows = gate
        .client
        .query_typed(
            "SELECT coalesce(sum(calls), 0)::bigint, \
                    coalesce(sum(calls) FILTER (WHERE funcname = $2), 0)::bigint \
             FROM pg_stat_xact_user_functions WHERE schemaname = $1",
            &[(&rig.schema, Type::TEXT), (&function, Type::TEXT)],
        )
        .await?;
    gate.client.batch_execute("ROLLBACK").await?;
    let row = rows.first().ok_or("no row")?;
    Ok((row.get::<_, i64>(0), row.get::<_, i64>(1)))
}

#[tokio::test]
async fn the_members_read_counts_running_attempts_without_reading_a_call() -> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    for span in 1..=3 {
        queued(&rig, span).await?;
    }
    let claimed = rig
        .backend
        .claim_invocations(claiming(&responder, "claim-1", 3)?)
        .await?;
    assert_eq!(claimed.invocations.len(), 3);

    let read = call_rows_read_by(
        &rig,
        &format!(
            "SELECT * FROM \"{}\".members_of('{OP}', '{}')",
            rig.schema, responder.node_id
        ),
    )
    .await?;

    assert_eq!(read, 0, "call rows read to count three running attempts");
    Ok(())
}

#[tokio::test]
async fn a_claim_and_a_dispatch_of_an_unlimited_op_make_the_same_function_calls_with_running_attempts()
-> Result<(), BoxError> {
    let rig = rig(Duration::from_secs(30)).await?;
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    let claim_of = |rig: &Rig, claim: &str| {
        rig.sql(
            "claim_invocations",
            &format!(
                "'{claim}', '{}', '{}', '{}', 1, 30000000, 3000000, 64, ''",
                responder.reg_id, responder.session_id, responder.node_id
            ),
        )
    };
    let dispatch_of = |rig: &Rig, call: &str, claim: &str| {
        rig.sql(
            "dispatch_and_claim",
            &format!(
                "'{call}', 'default', 1, {}, '', '0101010101010101', ARRAY[]::text[], 0, '{claim}', '{}', '{}', \
                 '{}', 30000000, 3000000, 64",
                START + 30_000_000,
                responder.reg_id,
                responder.session_id,
                responder.node_id
            ),
        )
    };
    let counted = "group_running_attempts";

    queued(&rig, 1).await?;
    let claim_without = function_calls_of(&rig, &claim_of(&rig, "claim-a"), counted).await?;
    let waiting = admitted(&rig).await?.to_string();
    let dispatch_without =
        function_calls_of(&rig, &dispatch_of(&rig, &waiting, "claim-b"), counted).await?;

    for span in 2..=3 {
        queued(&rig, span).await?;
    }
    rig.backend
        .claim_invocations(claiming(&responder, "claim-running", 2)?)
        .await?;
    let claim_with = function_calls_of(&rig, &claim_of(&rig, "claim-c"), counted).await?;
    let dispatch_with =
        function_calls_of(&rig, &dispatch_of(&rig, &waiting, "claim-d"), counted).await?;

    assert!(
        claim_without.0 > 0 && dispatch_without.0 > 0,
        "{claim_without:?} {dispatch_without:?}"
    );
    assert_eq!(
        (claim_with, dispatch_with),
        (claim_without, dispatch_without),
        "function calls (all, running counts) with two running attempts against none"
    );
    assert_eq!((claim_with.1, dispatch_with.1), (0, 0));
    Ok(())
}

#[tokio::test]
async fn status_and_result_reads_made_together_share_one_transaction() -> Result<(), BoxError> {
    let node = tapped().await?;
    node.backend.cluster_counts().await?;
    let ids: Vec<CallId> = (0..5).map(|_| CallId::generate()).collect();

    let before = node.tap.sent();
    let (first, second, third, fourth, fifth) = tokio::join!(
        node.backend.call_status(&ids[0]),
        node.backend.call_status(&ids[1]),
        node.backend.call_status(&ids[2]),
        node.backend.result(&ids[3]),
        node.backend.result(&ids[4]),
    );
    for answer in [first, second, third] {
        assert_eq!(answer?, None);
    }
    assert!(fourth?.is_none() && fifth?.is_none());
    let sent = node.tap.sent().since(before);

    assert_eq!(
        sent.simple_queries, 4,
        "one transaction for the three status reads and one for the two result reads: {sent:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_reads_of_a_batch_are_sent_without_waiting_for_one_another_s_answers()
-> Result<(), BoxError> {
    let node = tapped().await?;
    node.backend.call_status(&CallId::generate()).await?;
    let ids: Vec<CallId> = (0..3).map(|_| CallId::generate()).collect();

    node.tap.hold_answers_until(3);
    let answered = tokio::time::timeout(
        Duration::from_secs(30),
        async {
            tokio::join!(
                node.backend.call_status(&ids[0]),
                node.backend.call_status(&ids[1]),
                node.backend.call_status(&ids[2]),
            )
        },
    )
    .await
    .expect("the answers were held until three reads were sent, and a read sent after the answer of another never was");

    for answer in [answered.0, answered.1, answered.2] {
        assert_eq!(answer?, None);
    }
    assert_eq!(
        node.tap.accepted(),
        1,
        "every sync the hold counted was the batch's own: the node has one connection"
    );
    Ok(())
}

#[tokio::test]
async fn a_call_opens_its_transaction_at_read_committed_with_the_command_timeout_as_its_statement_timeout()
-> Result<(), BoxError> {
    let node = tapped().await?;
    node.backend.cluster_counts().await?;
    let before = node.tap.queries().len();

    node.backend.call_status(&CallId::generate()).await?;

    let queries = node.tap.queries();
    let opening = queries.get(before).map_or("", String::as_str);
    assert!(
        opening.starts_with(
            "BEGIN ISOLATION LEVEL READ COMMITTED; SET LOCAL statement_timeout = 60000"
        ),
        "{}",
        opening.chars().take(200).collect::<String>()
    );
    assert_eq!(queries.get(before + 1).map(String::as_str), Some("COMMIT"));
    Ok(())
}

#[tokio::test]
async fn a_batched_status_read_answers_each_call_as_a_read_of_its_own_does() -> Result<(), BoxError>
{
    let rig = rig(Duration::from_secs(30)).await?;
    let responder = registration(NodeId::generate())?;
    rig.backend.register(responder.clone()).await?;
    queued(&rig, 1).await?;
    let waiting = admitted(&rig).await?;
    let unknown = CallId::generate();

    let (known, none, again) = tokio::join!(
        rig.backend.call_status(&waiting),
        rig.backend.call_status(&unknown),
        rig.backend.call_status(&waiting),
    );
    let alone = rig
        .backend
        .call(&waiting)
        .await?
        .as_ref()
        .map(CallStatus::of_record);

    assert_eq!((known?, none?, again?), (alone.clone(), None, alone));
    Ok(())
}

#[tokio::test]
async fn a_status_read_whose_record_cannot_be_read_fails_alone_in_its_batch() -> Result<(), BoxError>
{
    let rig = rig(Duration::from_secs(30)).await?;
    let good = queued(&rig, 1).await?;
    let bad = queued(&rig, 2).await?;
    let other = queued(&rig, 3).await?;
    support::administer(
        rig.running.admin_url(),
        &format!(
            "UPDATE \"{}\".calls SET state = 'NOT_A_STATE' WHERE call_id = '{bad}'",
            rig.schema
        ),
    )
    .await?;

    let (tap, reader) = tapped_beside(&rig).await?;
    let before = tap.sent();

    let (first, broken, last) = tokio::join!(
        reader.call_status(&good),
        reader.call_status(&bad),
        reader.call_status(&other),
    );
    let sent = tap.sent().since(before);

    assert_eq!(
        sent.simple_queries, 2,
        "the three reads shared one transaction, so the one that fails is a failure in a batch: {sent:?}"
    );
    assert!(
        first?.is_some() && last?.is_some(),
        "the calls that can be read are answered"
    );
    assert!(
        matches!(broken, Err(ostrel_backend::BackendError::Internal { .. })),
        "{broken:?}"
    );
    Ok(())
}

/// A second node on the schema of `rig`, whose one connection goes through a tap.
async fn tapped_beside(rig: &Rig) -> Result<(Tap, PostgresBackend), BoxError> {
    let tap = Tap::start(rig.running.node_address()?).await?;
    let settings = PostgresSettings::new(
        &rig.running.node_url_through(&tap.address())?,
        None,
        SchemaName::new(&rig.schema)?,
        NonZeroU32::MIN,
        Duration::from_secs(30),
    )?
    .without_notifications();
    let backend = PostgresBackend::connect_with_clock(settings, Arc::clone(&rig.clock)).await?;
    Ok((tap, backend))
}

#[tokio::test]
async fn subscriptions_made_together_settle_once_on_the_listen_connection() -> Result<(), BoxError>
{
    let node = tapped_as(true).await?;

    let before = node.tap.sent();
    let ids: Vec<CallId> = (0..6).map(|_| CallId::generate()).collect();
    let channels: Vec<[Channel; 1]> = ids.iter().map(|id| [Channel::Call(*id)]).collect();
    let subscribed = tokio::join!(
        node.backend.subscribe(&channels[0]),
        node.backend.subscribe(&channels[1]),
        node.backend.subscribe(&channels[2]),
        node.backend.subscribe(&channels[3]),
        node.backend.subscribe(&channels[4]),
        node.backend.subscribe(&channels[5]),
    );
    let sent = node.tap.sent().since(before);

    for subscription in [
        subscribed.0,
        subscribed.1,
        subscribed.2,
        subscribed.3,
        subscribed.4,
        subscribed.5,
    ] {
        drop(subscription?);
    }
    assert_eq!(
        sent.simple_queries, 1,
        "six subscriptions made together, one settle of the one listen connection: {sent:?}"
    );
    Ok(())
}
