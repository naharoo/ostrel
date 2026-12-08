//! What the SDK does when the connection of a call to its node breaks: before the node said it accepted the
//! call, and after.

use std::error::Error;

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::{
    Attachment, CallError, CallTimeout, Client, Completion, Executed, Failure, Interruption,
    OutcomeCode,
};
use ostrel_testkit::example_contract::{OrdersClient, OrdersCreateError, pb};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, create_call, invoice_of, issue_call,
    move_call, written,
};

/// How a keyed call whose first submission never got its `Accepted` is taken from the caller: by a cut of its
/// connection, or by a node that drains and tells it the call moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parting {
    Cut,
    Moved,
}

fn create_request(order: &str) -> pb::CreateOrderRequest {
    pb::CreateOrderRequest {
        order_id: order.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    }
}

type Created = Result<pb::CreateOrderResponse, CallError<OrdersCreateError>>;

/// A keyed `Orders/Create` through the generated client whose first `Accepted` the relay swallows, and which the
/// caller loses to `parting` before it ever reads one: what the caller got, the relay and the responder.
async fn create_that_lost_its_first_accepted(
    cluster: &Cluster,
    parting: Parting,
    order: &str,
) -> Result<(Created, FrameRelay, ResponderProcess), Box<dyn Error>> {
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 2).await?;
    relay.swallow_next(Rpc::Invoke, Direction::ToClient, "Accepted")?;

    let timeout = CallTimeout::try_from(LONG_CALL)?;
    let call = async {
        OrdersClient::new(&caller)
            .create(create_request(order))
            .timeout(timeout)
            .await
    };
    let driver = async {
        let seen: Result<(), Box<dyn Error>> = async {
            relay
                .until_count(
                    "the accepted the caller never gets",
                    Rpc::Invoke,
                    Direction::ToClient,
                    "Accepted",
                    1,
                    GRACE,
                )
                .await?;
            match parting {
                Parting::Cut => cutter.cut_connections(),
                Parting::Moved => {
                    relay.point_at(vec![cluster.data_address(2)]);
                    cluster
                        .nodes
                        .first()
                        .ok_or("the cluster has no node")?
                        .terminate()?;
                }
            }
            relay
                .until_count(
                    "the call submitted again",
                    Rpc::Invoke,
                    Direction::ToNode,
                    "Header",
                    2,
                    GRACE,
                )
                .await?;
            responder
                .event("the handler starting", &format!("started {order}"), GRACE)
                .await?;
            Ok(())
        }
        .await;
        // Whatever the driver saw, the gate opens, so that a call whose driver failed ends and the failure is
        // reported instead of a hang.
        drop(responder.release("held").await);
        seen
    };
    let (answer, seen) = bounded("the call recovered", GRACE * 3, async {
        tokio::join!(call, driver)
    })
    .await?;
    if let Err(unseen) = seen {
        return Err(format!("{unseen}; the call answered {answer:?}").into());
    }
    Ok((answer, relay, responder))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_of_a_generated_client_whose_connection_was_cut_before_accepted_is_submitted_again_and_answers_once()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("keyed-cut");

    let (answer, relay, responder) =
        create_that_lost_its_first_accepted(&cluster, Parting::Cut, &order).await?;

    let response = answer.map_err(|failure| format!("{failure:?}"))?;
    assert_eq!(response.order_id, order);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 2);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    assert_eq!(
        relay.swallowed(Rpc::Invoke, Direction::ToClient, "Accepted")?,
        1
    );
    assert_eq!(
        relay.count(Rpc::Invoke, Direction::ToClient, "Accepted")?,
        2
    );
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToClient, "Moved")?, 0);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_of_a_generated_client_that_a_draining_node_moved_before_accepted_is_submitted_again_and_answers_once()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("keyed-moved");

    let (answer, relay, responder) =
        create_that_lost_its_first_accepted(&cluster, Parting::Moved, &order).await?;

    let response = answer.map_err(|failure| format!("{failure:?}"))?;
    assert_eq!(response.order_id, order);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 2);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    assert_eq!(
        relay.swallowed(Rpc::Invoke, Direction::ToClient, "Accepted")?,
        1
    );
    assert_eq!(
        relay.count(Rpc::Invoke, Direction::ToClient, "Accepted")?,
        2
    );
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToClient, "Moved")?, 1);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// How a call of an op that is never submitted again ended, for the caller that made it.
#[derive(Debug)]
enum Ended {
    Failed(Failure),
    Otherwise(String),
}

/// Makes `call` of a caller whose first `Accepted` the relay swallows and whose connection is then cut, and says
/// what the caller was told, with the relay and the responder it went through.
async fn failure_of_a_call_never_submitted_again(
    cluster: &Cluster,
    order: &str,
    call: impl AsyncFnOnce(&Client) -> Result<(), Ended>,
) -> Result<(Failure, FrameRelay, ResponderProcess), Box<dyn Error>> {
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 2).await?;
    relay.swallow_next(Rpc::Invoke, Direction::ToClient, "Accepted")?;

    let driver = async {
        relay
            .until_count(
                "the accepted the caller never gets",
                Rpc::Invoke,
                Direction::ToClient,
                "Accepted",
                1,
                GRACE,
            )
            .await?;
        cutter.cut_connections();
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
        Ok::<(), Box<dyn Error>>(())
    };
    let (ended, seen) = bounded("the call ending", GRACE * 3, async {
        tokio::join!(call(&caller), driver)
    })
    .await?;
    if let Err(unseen) = seen {
        return Err(format!("{unseen}; the call ended {ended:?}").into());
    }
    match ended {
        Err(Ended::Failed(failure)) => Ok((failure, relay, responder)),
        Err(Ended::Otherwise(what)) => Err(what.into()),
        Ok(()) => Err("the call that was never accepted succeeded".into()),
    }
}

fn assert_interrupted_before_accepted(failure: &Failure) {
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Unavailable, Executed::Unknown, ""),
        "{failure:?}"
    );
    assert!(
        matches!(
            failure.interruption(),
            Some(Interruption::BeforeAccepted { .. })
        ),
        "{failure:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn when_the_sdk_loses_its_connection_to_a_node_it_attaches_once_and_still_gets_the_result()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 0).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("reattach");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);

    let waiting = tokio::spawn(handle.result());
    cutter.cut_connections();
    relay
        .until_count(
            "the attach after the cut",
            Rpc::Attach,
            Direction::ToNode,
            "Header",
            1,
            GRACE,
        )
        .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE, waiting).await??;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 1);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_connection_broke_before_accepted_is_never_submitted_again_and_the_caller_is_told_it_may_have_run()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 0).await?;
    relay.swallow_next(Rpc::Invoke, Direction::ToClient, "Accepted")?;
    // Held, so that the call cannot end before the cut: an answer that reached the caller before its
    // `Accepted` would be a protocol violation, not a broken connection.
    let order = Behaviour::Gate("held".to_owned()).order_id("unaccepted");
    let admitted_before = written(&cluster).await?.admitted;

    let (started, cut) = tokio::join!(caller.start(issue_call(&order, LONG_CALL)?), async {
        relay
            .until_count(
                "the accepted the caller never gets",
                Rpc::Invoke,
                Direction::ToClient,
                "Accepted",
                1,
                GRACE,
            )
            .await?;
        cutter.cut_connections();
        Ok::<(), ostrel_e2e::wait::Stalled>(())
    });
    cut?;

    let failure = started
        .err()
        .ok_or("the call that was never accepted started")?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Unavailable, Executed::Unknown, ""),
        "{failure:?}"
    );
    assert!(
        matches!(
            failure.interruption(),
            Some(Interruption::BeforeAccepted { .. })
        ),
        "{failure:?}"
    );
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until("the call admitted once", GRACE, || async {
        ((written(&cluster).await.ok()?.admitted - admitted_before - 1.0).abs() < 0.5).then_some(())
    })
    .await?;
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unkeyed_call_of_a_generated_client_whose_connection_was_cut_before_accepted_is_never_submitted_again_and_the_caller_is_told_it_may_have_run()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("unkeyed-cut");
    let timeout = CallTimeout::try_from(LONG_CALL)?;

    let (failure, relay, responder) =
        failure_of_a_call_never_submitted_again(&cluster, &order, async |caller| {
            match OrdersClient::new(caller)
                .r#move(pb::CancelOrderRequest {
                    order_id: order.clone(),
                })
                .timeout(timeout)
                .await
            {
                Ok(answered) => Err(Ended::Otherwise(format!("the call answered {answered:?}"))),
                Err(CallError::Ostrel(failure)) => Err(Ended::Failed(failure)),
                Err(declared @ CallError::App(_)) => {
                    Err(Ended::Otherwise(format!("the call ended {declared:?}")))
                }
            }
        })
        .await?;

    assert_interrupted_before_accepted(&failure);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_most_once_keyed_call_of_a_generated_client_cut_before_accepted_is_never_submitted_again_and_the_caller_is_told_it_may_have_run()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let reservation = Behaviour::Gate("held".to_owned()).order_id("reserve-cut");
    let timeout = CallTimeout::try_from(LONG_CALL)?;

    let (failure, relay, responder) =
        failure_of_a_call_never_submitted_again(&cluster, &reservation, async |caller| {
            match OrdersClient::new(caller)
                .reserve(pb::ReserveRequest {
                    reservation_id: Some(reservation.clone()),
                    sku: "A-1".to_owned(),
                })
                .timeout(timeout)
                .await
            {
                Ok(answered) => Err(Ended::Otherwise(format!("the call answered {answered:?}"))),
                Err(CallError::Ostrel(failure)) => Err(Ended::Failed(failure)),
                Err(declared @ CallError::App(_)) => {
                    Err(Ended::Otherwise(format!("the call ended {declared:?}")))
                }
            }
        })
        .await?;

    assert_interrupted_before_accepted(&failure);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    responder
        .exactly(&format!("started {reservation}"), 1)
        .await?;
    Ok(())
}

/// The node ignores a key in the header of an op whose key is a request field, so a call that names one and is
/// not marked as keyed by its request is a call the node cannot tell from a new one.
#[tokio::test(flavor = "multi_thread")]
async fn a_hand_built_call_that_names_a_key_the_node_ignores_is_never_submitted_again() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("named-key-cut");

    let (failure, relay, responder) =
        failure_of_a_call_never_submitted_again(&cluster, &order, async |caller| {
            let call = create_call(&order, LONG_CALL)
                .map_err(|unbuilt| Ended::Otherwise(unbuilt.to_string()))?
                .idempotency_key("a-key-the-node-ignores".to_owned());
            match caller.start(call).await {
                Ok(started) => Err(Ended::Otherwise(format!("the call started {started:?}"))),
                Err(failure) => Err(Ended::Failed(failure)),
            }
        })
        .await?;

    assert_interrupted_before_accepted(&failure);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_rejects_a_named_key_for_an_op_that_has_no_key_source_and_runs_nothing() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let behaviour = Behaviour::Answer;
    let order = behaviour.order_id("named-key-rejected");

    let call = move_call(&behaviour, "named-key-rejected", LONG_CALL)?
        .idempotency_key("a-key-for-no-key-source".to_owned());
    let started = caller.start(call).await;

    let Ok(Attachment::Ended(Completion::Failed(rejected))) = started else {
        return Err(format!("the call started {started:?}").into());
    };
    assert_eq!(
        (
            rejected.code(),
            rejected.executed(),
            rejected.detail(),
            rejected.interruption()
        ),
        (
            OutcomeCode::Rejected,
            Executed::No,
            "the op does not take an idempotency key",
            None
        )
    );
    responder.exactly(&format!("started {order}"), 0).await?;
    Ok(())
}

/// What the node announces is read here; what the sdk does with it (a stream is broken after three of the
/// intervals its `Accepted` frame named, and a re-attached stream follows its own) is pinned by the sdk's own tests,
/// where no real time decides it.
#[tokio::test(flavor = "multi_thread")]
async fn the_node_announces_its_configured_keepalive_interval_in_the_accepted_frame_of_every_stream_a_call_has()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 2).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("keepalive-interval");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let waiting = tokio::spawn(handle.result());
    cutter.cut_connections();
    relay
        .until_count(
            "the accepted of the attached stream",
            Rpc::Attach,
            Direction::ToClient,
            "Accepted",
            1,
            GRACE,
        )
        .await?;
    responder.release("held").await?;
    bounded("the result", GRACE, waiting).await??;

    let configured = Some(prost_types::Duration {
        seconds: 2,
        nanos: 0,
    });
    assert_eq!(relay.keepalive_intervals(), [configured, configured]);
    Ok(())
}
