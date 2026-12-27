//! A node as a caller meets it when it is offered more admissions than it holds: the node's own pacing, with
//! the cap and the queue its config sets, refuses the excess before any Backend command.

use std::error::Error;
use std::future::IntoFuture as _;
use std::sync::Arc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::Embedding;
use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_contract_fixtures::example_contract::{DESCRIPTOR_SET, OrdersClient, PACKAGE, pb};
use ostrel_sdk::{CallError, Executed, OutcomeCode};
use tokio::task::JoinSet;

use super::*;
use crate::stall::within;
use crate::tapped_backend::{Tap, TappedBackend};

type TestResult = Result<(), Box<dyn Error>>;

/// How long a step waits for what it names before the test is called hung: a failure bound only.
const PATIENCE: Duration = Duration::from_secs(40);
/// The time a call is given. It is out of reach: ten times the longest bound of any step, on a node whose clock
/// is never moved, so that no call ends by its deadline in a test that passes or in one that is slow.
const CALL_TIME: Duration = Duration::from_secs(400);

fn admissions_made(tap: &Tap) -> usize {
    tap.admitted
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .len()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_offered_more_admissions_than_its_cap_and_queue_hold_refuses_the_excess_before_the_backend()
-> TestResult {
    let tap = Arc::new(Tap::default());
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new(SystemClock.now()));
    let (embedding, bound) = Embedding::on(clock);
    let tapped = Arc::clone(&tap);
    let embedding = embedding.decorating(Box::new(move |opened| {
        Box::new(TappedBackend::around(opened, tapped))
    }));
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.node.admission_queue_bound = 1;
    settings.config.node.admission_max_in_flight = 1;
    let node = Node::start_embedded(settings, embedding, bound).await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let gate = tap.hold_admissions();
    let call = |order: &str| {
        OrdersClient::new(&client)
            .r#move(pb::CancelOrderRequest {
                order_id: order.to_owned(),
            })
            .timeout(CALL_TIME)
            .into_future()
    };

    let first = tokio::spawn(call("o-1"));
    within(
        "the first admission reaching the Backend",
        PATIENCE,
        async {
            while admissions_made(&tap) < 1 {
                tokio::task::yield_now().await;
            }
        },
    )
    .await?;
    let mut offered = JoinSet::new();
    offered.spawn(call("o-2"));
    offered.spawn(call("o-3"));

    let refused = within(
        "one of the two admissions offered past the cap ending",
        PATIENCE,
        offered.join_next(),
    )
    .await?
    .ok_or("both offered admissions vanished")??;
    let Err(CallError::Ostrel(failure)) = refused else {
        return Err(format!("expected the node to refuse an admission, got {refused:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::No);
    assert_eq!(failure.detail_code(), "ADMISSION_QUEUE_FULL");
    assert_eq!(
        admissions_made(&tap),
        1,
        "the refusal sent the Backend nothing"
    );

    let _opened = gate.send(true);
    let _first = within("the first call ending", PATIENCE, first).await??;
    let _queued = within("the queued call ending", PATIENCE, offered.join_next())
        .await?
        .ok_or("the queued admission vanished")??;
    assert_eq!(
        admissions_made(&tap),
        2,
        "the queued admission reached the Backend in its turn"
    );
    node.shutdown().await?;
    Ok(())
}
