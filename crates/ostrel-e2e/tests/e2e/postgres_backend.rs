//! A cluster on Postgres: a call crosses nodes by notifications alone, by the poll alone where the pooler in front
//! of the database allows no `LISTEN`, and `ostrel migrate` writes the layout that a node refuses to start
//! without, without paying for the connections that listen.

use std::time::Duration;

use ostrel_contract_fixtures::billing_contract;
use ostrel_contract_fixtures::example_contract;
use ostrel_contract_fixtures::example_contract::{FeedClient, pb};
use ostrel_e2e::cluster::{ClusterError, ClusterOptions, Deployment, Migration};
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions, OptionsError};
use ostrel_e2e::node::StartError;
use ostrel_e2e::node_config::{Extra, PostgresSection, Timing};
use ostrel_e2e::postgres::{PostgresCluster, PostgresStack, Route};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::Stream;

use crate::support::{
    BILLING_PACKAGE, LONG_CALL, Test, accepted, failed, invoice_of, issue_call, options,
};
use ostrel_sdk::{Executed, OutcomeCode};

/// Far beyond what any scenario waits, so a call that ends in time was woken by a notification.
const FAR_AWAY: Duration = Duration::from_mins(10);
const QUEUE_WATCH_OPEN: &str = "a registration's queue watch is open";
const CALL_WATCH_OPEN: &str = "a call watch is open";
const GROUP: &str = "warehouse";
const CALLER_NODE: usize = 0;
const RESPONDER_NODE: usize = 1;

fn debug_logging() -> Extra {
    Extra {
        log_level: Some("debug".to_owned()),
        ..Extra::default()
    }
}

/// Nodes whose every periodic wake is out of reach: the poll, the reapers, the sweeps and the keepalive of an open
/// call, whose tick reads the call again for the party that waits on it.
fn notified(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            poll_interval: FAR_AWAY,
            reaper_interval: FAR_AWAY,
            sweep_interval: FAR_AWAY,
            invoke_keepalive_interval: FAR_AWAY,
            ..Timing::default()
        },
        extra: debug_logging(),
        ..options(nodes)
    }
}

/// Nodes that find out by their poll, which is a quarter of a second.
fn polling(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: debug_logging(),
        ..options(nodes)
    }
}

async fn serving_contracts(cluster: &Deployment) -> Test {
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        (BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        assert_eq!(pushed.status, 200, "{package}: {:?}", pushed.body);
    }
    Ok(())
}

async fn until_logged_by(
    deployment: &Deployment,
    node: usize,
    what: &'static str,
    message: &'static str,
    field: &'static str,
    value: &str,
) -> Test {
    until(what, GRACE, || async {
        deployment
            .node(node)
            .logs
            .says(message, field, value)
            .then_some(())
    })
    .await?;
    Ok(())
}

/// Whether any node of `deployment` logged `message` with `field` set to `value`.
fn any_node_says(deployment: &Deployment, message: &str, field: &str, value: &str) -> bool {
    deployment
        .nodes
        .iter()
        .any(|node| node.logs.says(message, field, value))
}

/// Ends every node of `deployment` and returns once the output of each is complete, so that a line a node never
/// logged is read as absent from everything it logged, and not from what the reader of its pipe had reached.
async fn after_the_nodes_ended(deployment: &mut Deployment) -> Test {
    for node in &mut deployment.nodes {
        node.kill().await?;
    }
    Ok(())
}

/// A call from the caller's node to a responder of the other node, held at a gate until the caller's watch of
/// the call is open and then released, and the call id it carried. The order is named by `tag`, and the answer
/// must carry the invoice number of that order alone. The call ends by whatever wakes the parties.
async fn held_call_answered(
    cluster: &Deployment,
    tag: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let mut responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id(tag);

    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id().to_string();
    let waiting = bounded("the call ending", GRACE, handle.result());
    let started_then_released = async {
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
        responder.release("held").await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (completion, released) = tokio::join!(waiting, started_then_released);
    released?;

    assert_eq!(invoice_of(completion?)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(call_id)
}

/// The call is answered where the poll is out of reach, so a notification of the queue woke the responder and a
/// notification of the call woke the caller; each watch is open on its node before the call is made or answered.
async fn notified_call_answered(cluster: &Deployment) -> Test {
    let mut responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    until_logged_by(
        cluster,
        RESPONDER_NODE,
        "the queue watch of the responder's registration being open on its node (else it polls, ten minutes away)",
        QUEUE_WATCH_OPEN,
        "group",
        GROUP,
    )
    .await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-notified");

    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id().to_string();
    let waiting = bounded("the call ending", GRACE, handle.result());
    let started_then_released = async {
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
        until_logged_by(
            cluster,
            CALLER_NODE,
            "the call watch of the caller being open on its node (else it polls, ten minutes away)",
            CALL_WATCH_OPEN,
            "call_id",
            &call_id,
        )
        .await?;
        responder.release("held").await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (completion, released) = tokio::join!(waiting, started_then_released);
    released?;

    assert_eq!(invoice_of(completion?)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_for_an_idle_responder_on_another_node_is_claimed_and_answered_by_notifications_alone()
-> Test {
    let cluster = PostgresCluster::start(notified(3), Route::Direct).await?;
    serving_contracts(&cluster).await?;

    notified_call_answered(&cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn notifications_reach_every_node_when_the_section_asks_for_four_listen_connections() -> Test
{
    let stack = PostgresStack::start(Route::Direct).await?;
    let section = PostgresSection {
        listen_connections: Some(4),
        ..stack.section()
    };
    let cluster = PostgresCluster::start_on(&stack, section, notified(3), Migration::Run).await?;
    serving_contracts(&cluster).await?;

    notified_call_answered(&cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn notifications_reach_every_node_through_a_pooler_when_the_listen_connections_go_straight_to_the_server()
-> Test {
    let cluster = PostgresCluster::start(notified(3), Route::PgBouncerWithDirectListenUrl).await?;
    serving_contracts(&cluster).await?;

    notified_call_answered(&cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_is_answered_by_the_poll_alone_behind_a_transaction_pooler_with_notifications_off()
-> Test {
    let mut cluster = PostgresCluster::start(polling(3), Route::PgBouncer).await?;
    serving_contracts(&cluster).await?;

    let call_id = held_call_answered(&cluster, "o-postgres").await?;
    after_the_nodes_ended(&mut cluster).await?;

    assert!(
        !any_node_says(&cluster, CALL_WATCH_OPEN, "call_id", &call_id),
        "a node opened a watch of a call on a Backend that publishes nothing"
    );
    assert!(
        !any_node_says(&cluster, QUEUE_WATCH_OPEN, "group", GROUP),
        "a node opened the queue watch of a registration on a Backend that publishes nothing"
    );
    Ok(())
}

/// The items of a `Feed/Watch` of more than its window of four, which the caller reads to the end: the Responder
/// waits for credit at the window's boundary and the caller's node must find the grant to tell it.
async fn a_watch_longer_than_its_window_is_read_to_the_end(cluster: &Deployment) -> Test {
    const ITEMS: usize = 10;
    let responder = cluster.feed_responder(RESPONDER_NODE, "feeders", 4)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let mut events = FeedClient::new(&caller)
        .watch(pb::CancelOrderRequest {
            order_id: ITEMS.to_string(),
        })
        .await?;

    let mut statuses = Vec::new();
    while let Some(item) = bounded(
        "the next item of the watch",
        GRACE,
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut events).poll_next(cx)),
    )
    .await?
    {
        statuses.push(item?.status);
    }

    assert_eq!(
        statuses,
        (0..ITEMS)
            .map(|number| number.to_string())
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_longer_than_its_window_is_read_to_the_end_behind_a_pooler_with_notifications_off()
-> Test {
    let cluster = PostgresCluster::start(polling(2), Route::PgBouncer).await?;
    serving_contracts(&cluster).await?;

    a_watch_longer_than_its_window_is_read_to_the_end(&cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_longer_than_its_window_is_read_to_the_end_with_notifications_on() -> Test {
    let cluster = PostgresCluster::start(polling(2), Route::Direct).await?;
    serving_contracts(&cluster).await?;

    a_watch_longer_than_its_window_is_read_to_the_end(&cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_on_postgres_asked_for_a_latency_reaches_the_server_through_a_relay_and_answers_calls()
-> Test {
    const LATENCY: Duration = Duration::from_millis(5);
    /// A call is admitted, claimed and given its result, each a Backend method that waits for one answer, and the
    /// link delays the request and the answer.
    const METHODS_OF_A_CALL: u32 = 3;
    let slow = ClusterOptions {
        extra: Extra {
            backend_latency: Some(LATENCY),
            ..debug_logging()
        },
        ..options(2)
    };
    let mut cluster = PostgresCluster::start(slow, Route::Direct).await?;
    serving_contracts(&cluster).await?;

    let began = std::time::Instant::now();
    held_call_answered(&cluster, "o-postgres-slow").await?;
    let took = began.elapsed();

    assert!(
        took >= LATENCY * 2 * METHODS_OF_A_CALL,
        "a call that crossed the delayed link took {took:?}"
    );
    for node in 0..2 {
        let relay = cluster
            .node(node)
            .backend_relay()
            .ok_or("the node was asked for a latency and has no relay")?;
        assert!(
            relay.accepted() >= 1,
            "the connections of node {node} to the server did not go through its relay"
        );
    }
    after_the_nodes_ended(&mut cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn two_deployments_in_one_database_keep_their_calls_apart() -> Test {
    let stack = PostgresStack::start(Route::Direct).await?;
    let first =
        PostgresCluster::start_on(&stack, stack.section(), polling(2), Migration::Run).await?;
    let second =
        PostgresCluster::start_on(&stack, stack.section(), polling(2), Migration::Run).await?;
    serving_contracts(&first).await?;
    serving_contracts(&second).await?;
    assert_ne!(first.section.schema, second.section.schema);

    let (answered_first, answered_second) = tokio::join!(
        held_call_answered(&first, "o-first"),
        held_call_answered(&second, "o-second")
    );

    answered_first?;
    answered_second?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_refuses_to_start_on_a_schema_nobody_migrated_and_serves_once_ostrel_migrate_ran()
-> Test {
    let stack = PostgresStack::start(Route::Direct).await?;
    let section = stack.section();

    let refused =
        PostgresCluster::start_on(&stack, section.clone(), polling(1), Migration::Skip).await;

    let Err(ClusterError::Node(StartError::Exited { status, output })) = refused else {
        return Err("a node started on a schema nobody migrated".into());
    };
    assert_eq!(status.code(), Some(1));
    assert!(
        output.contains("the backend has no data layout yet: run ostrel migrate"),
        "{output}"
    );

    let cluster = PostgresCluster::start_on(&stack, section, polling(2), Migration::Run).await?;
    serving_contracts(&cluster).await?;
    held_call_answered(&cluster, "o-postgres").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ostrel_migrate_opens_no_listen_connection_where_a_serving_node_refuses_to_start_without_one()
-> Test {
    let stack = PostgresStack::start(Route::PgBouncer).await?;
    let notifications_left_on = PostgresSection {
        notifications: true,
        command_timeout: Some(Duration::from_secs(3)),
        ..stack.section()
    };

    let refused = PostgresCluster::start_on(
        &stack,
        notifications_left_on.clone(),
        polling(1),
        Migration::Run,
    )
    .await;

    let Err(ClusterError::Node(StartError::Exited { status, output })) = refused else {
        return Err("a node whose notice cannot arrive through the pooler started, or `ostrel migrate` failed".into());
    };
    assert_eq!(status.code(), Some(1));
    assert!(
        output.contains("did not arrive on a connection that listens within 3s")
            && output.contains("backend.postgres.notifications.enabled"),
        "{output}"
    );

    let section = PostgresSection {
        notifications: false,
        ..notifications_left_on
    };
    let cluster = PostgresCluster::start_on(&stack, section, polling(2), Migration::Skip).await?;
    serving_contracts(&cluster).await?;
    held_call_answered(&cluster, "o-postgres").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn options_that_contradict_each_other_stop_a_cluster_on_postgres_as_they_stop_one_on_redis()
-> Test {
    let doubled = ClientSpec::with_secret("e2e-other", "other-secret")?;
    let contradicting = ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![doubled.clone(), doubled],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(1)
    };

    let started = PostgresCluster::start(contradicting, Route::Direct).await;

    let Err(ClusterError::Options(refused)) = started else {
        return Err("a cluster of two clients with one id started on Postgres".into());
    };
    assert_eq!(
        refused,
        OptionsError::DuplicateClient {
            client: "e2e-other".to_owned()
        }
    );
    Ok(())
}

/// How long a node waits for the answer of one command, which a held relay never answers within.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(1);
/// The call's own deadline, which alone ends the retries of an admission the server does not answer.
const DEADLINE: Duration = Duration::from_secs(20);
/// Calls issued together before the relays are held: admissions that overlap take a connection of the caller's pool
/// each, so the pool grows past what the loops of the node use at one moment.
const WARM_UP_CALLS: [&str; 6] = [
    "o-warm-1", "o-warm-2", "o-warm-3", "o-warm-4", "o-warm-5", "o-warm-6",
];
/// The connections of the caller's pool the scenario waits to see open before it holds the relays, so that the
/// admission it is about finds one of them idle and is sent, instead of opening one through a held relay, which
/// the pool gives up on as a connection that was never made.
const IDLE_CONNECTIONS_WANTED: usize = 3;
/// What the bound of the wait for the end of a call adds to its deadline, which the load of the machine stretches.
const DEADLINE_SLACK: Duration = Duration::from_secs(40);

/// Nodes that reach the server through relays the scenario holds, and whose admissions may be retried a thousand
/// times, half a second apart, so that only the call's deadline ends them.
fn retrying_admission(nodes: usize) -> ClusterOptions {
    let mut cluster = options(nodes);
    cluster.extra.backend_latency = Some(Duration::from_millis(1));
    cluster
        .extra
        .sections
        .push("caps:\n  max_retry_attempts: 1000\n".to_owned());
    cluster.extra.options.retry = Some(ostrel_e2e::config_options::RetrySpec {
        max_attempts: 1000,
        initial: Duration::from_millis(500),
        multiplier: 1,
        max: Duration::from_millis(500),
        jitter: ostrel_gateway_proto::ostrel::Jitter::None,
        max_redeliveries: None,
        prefer_different_responder: None,
    });
    cluster
}

#[tokio::test(flavor = "multi_thread")]
async fn nodes_whose_server_crashed_and_recovered_answer_calls_again() -> Test {
    let mut cluster = PostgresCluster::start(polling(2), Route::Direct).await?;
    serving_contracts(&cluster).await?;
    let responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let before = Behaviour::Answer.order_id("o-before-the-crash");
    let answered = bounded(
        "the call before the crash ending",
        GRACE * 3,
        caller.call(issue_call(&before, LONG_CALL)?),
    )
    .await?;
    assert_eq!(invoice_of(answered)?, invoice_number(&before));

    cluster.stack.crash().await?;

    let after = Behaviour::Answer.order_id("o-after-the-crash");
    let answered = until("a call after the crash answered", GRACE * 3, || {
        Box::pin(async {
            let call = issue_call(&after, LONG_CALL).ok()?;
            let completion = bounded("the call ending", GRACE, caller.call(call))
                .await
                .ok()?;
            invoice_of(completion).ok()
        })
    })
    .await?;
    assert_eq!(answered, invoice_number(&after));
    after_the_nodes_ended(&mut cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_does_not_answer_until_after_the_deadline_ends_the_call_internal_backend_ambiguous()
-> Test {
    let stack = PostgresStack::start(Route::Direct).await?;
    let section = PostgresSection {
        command_timeout: Some(COMMAND_TIMEOUT),
        ..stack.section()
    };
    let mut cluster =
        PostgresCluster::start_on(&stack, section, retrying_admission(2), Migration::Run).await?;
    serving_contracts(&cluster).await?;
    let responder = cluster.responder(RESPONDER_NODE, GROUP, 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let warm_ups = WARM_UP_CALLS
        .iter()
        .map(|name| issue_call(&Behaviour::Answer.order_id(name), LONG_CALL))
        .collect::<Result<Vec<_>, _>>()?;
    let answered = bounded(
        "the warm-up calls ending",
        GRACE * 3,
        futures_util::future::join_all(warm_ups.into_iter().map(|call| caller.call(call))),
    )
    .await?;
    for completion in answered {
        invoice_of(completion)?;
    }
    let caller_relay = cluster.nodes[CALLER_NODE]
        .backend_relay()
        .ok_or("the node was asked for a latency and has no relay")?;
    bounded(
        "the connections of the caller's pool open",
        GRACE,
        caller_relay.until_relaying(IDLE_CONNECTIONS_WANTED),
    )
    .await?;
    for node in &cluster.nodes {
        node.backend_relay()
            .ok_or("the node was asked for a latency and has no relay")?
            .hold()
            .await;
    }

    let completion = bounded(
        "the end of the call",
        DEADLINE + DEADLINE_SLACK,
        caller.call(issue_call("o-postgres-ambiguous", DEADLINE)?),
    )
    .await;
    for node in &cluster.nodes {
        if let Some(relay) = node.backend_relay() {
            relay.release();
        }
    }
    let failure = failed(completion?)?;

    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.detail_code().to_owned()
        ),
        (
            OutcomeCode::Internal,
            Executed::Unknown,
            "BACKEND_AMBIGUOUS".to_owned()
        )
    );
    after_the_nodes_ended(&mut cluster).await
}
