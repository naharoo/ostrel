//! A node that accepts a connection and never answers on it: the SDK gives the first rpc up
//! after its attempt bound, which a manual clock moves, and goes on over a connection of its own.
//!
//! The link is a relay in front of the node. A connection that is silent is one the relay was told to swallow:
//! it reads and drops what crosses it in both directions and keeps it open. Telling the relay to swallow the
//! connections that are open and to forward the ones that come after makes the first connection of a client the
//! silent one and the second the one that reaches the node.

use std::error::Error;
use std::time::Duration;

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_sdk::backoff::ReconnectBackoff;
use ostrel_sdk::time::waits;
use ostrel_sdk::{
    Attachment, CallState, CancelReason, Client, Completion, Executed, OutcomeCode, StatusRead,
};
use prost::Message as _;

use crate::support::{
    LONG_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

/// The default of the SDK's attempt bound.
const ATTEMPT_BOUND: Duration = ostrel_sdk::bounds::Bounds::DEFAULT_ATTEMPT;

/// A cluster of one node on a manual clock, a responder serving the orders and a relay in front of the node.
struct Silent {
    cluster: Cluster,
    responder: ostrel_e2e::responder_process::ResponderProcess,
    link: Proxy,
}

async fn silent_node() -> Result<Silent, Box<dyn Error>> {
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1))).await?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let link = Proxy::start(vec![cluster.data_address(0)]).await?;
    Ok(Silent {
        cluster,
        responder,
        link,
    })
}

impl Silent {
    /// A client of the node whose rpcs go through the relay.
    async fn caller(&self) -> Result<Client, Box<dyn Error>> {
        Ok(self
            .cluster
            .client_through_on_the_manual_clock(&self.link.endpoint(), 0)
            .await?)
    }

    /// Makes every connection the relay has silent, to the first rpc of a client that dials now.
    fn go_silent(&self) {
        self.link.swallow();
    }

    /// Answers once the client has dialled the relay and its rpc waits on its bound, then makes that connection
    /// the silent one for good and lets the connections after it through.
    async fn until_the_first_connection_is_the_silent_one(&self) -> Test {
        until("the client's connection", GRACE, || async {
            (self.link.accepted() == 1).then_some(())
        })
        .await?;
        self.cluster.until_sdk_asleep(waits::RPC_ATTEMPT, 1).await?;
        self.link.swallow_open_connections();
        self.link.forward();
        Ok(())
    }

    /// Moves the clock past the attempt bound.
    async fn past_the_bound(&self) -> Test {
        self.cluster.advance_clock(ATTEMPT_BOUND).await?;
        Ok(())
    }
}

/// A call held in the handler, which another client reads and cancels through the silent link.
async fn held_call(
    silent: &Silent,
    name: &str,
) -> Result<(Client, CallId, String), Box<dyn Error>> {
    let direct = silent.cluster.client_on_the_manual_clock(0).await?;
    let order = Behaviour::Gate(name.to_owned()).order_id(name);
    let handle = accepted(&direct, create_call(&order, LONG_CALL)?).await?;
    silent
        .responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    Ok((direct, handle.call_id(), order))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_get_call_to_a_node_that_never_answers_is_asked_again_on_a_fresh_connection_after_the_bound()
-> Test {
    let silent = silent_node().await?;
    let (_direct, call_id, _order) = held_call(&silent, "status").await?;
    let caller = silent.caller().await?;
    silent.go_silent();
    let reading =
        tokio::spawn(async move { caller.call_status(call_id, StatusRead::StateOnly).await });
    silent
        .until_the_first_connection_is_the_silent_one()
        .await?;
    assert_eq!(Cluster::sdk_wait(waits::RPC_ATTEMPT).ended, 0);

    silent.past_the_bound().await?;

    let status = bounded("the status read", GRACE, reading).await???;
    assert_eq!(status.state(), CallState::Running);
    assert_eq!(
        Cluster::sdk_wait(waits::RPC_ATTEMPT).ended,
        1,
        "the first asking ended at the bound and by nothing else"
    );
    assert_eq!(
        silent.link.accepted(),
        2,
        "the second asking was made on a connection of its own"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_to_a_node_that_never_answers_is_asked_again_on_a_fresh_connection_after_the_bound()
-> Test {
    let silent = silent_node().await?;
    let (_direct, call_id, _order) = held_call(&silent, "cancelled").await?;
    let caller = silent.caller().await?;
    silent.go_silent();
    let cancelling = tokio::spawn(async move {
        let reason = CancelReason::try_from("silent link".to_owned())?;
        Ok::<_, Box<dyn Error + Send + Sync>>(caller.cancel(call_id, reason).await?)
    });
    silent
        .until_the_first_connection_is_the_silent_one()
        .await?;

    silent.past_the_bound().await?;

    let snapshot = bounded("the cancel", GRACE, cancelling)
        .await??
        .map_err(|error| error.to_string())?;
    assert!(snapshot.cancel_requested(), "{snapshot:?}");
    assert_eq!(
        Cluster::sdk_wait(waits::RPC_ATTEMPT).ended,
        1,
        "the first asking ended at the bound and by nothing else"
    );
    assert_eq!(silent.link.accepted(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_invoke_to_a_node_that_never_answers_is_submitted_again_on_a_fresh_connection_and_served_once()
-> Test {
    let silent = silent_node().await?;
    let caller = silent.caller().await?;
    silent.go_silent();
    let order = "keyed-silent";
    let call = create_call(order, LONG_CALL)?
        .idempotency_key(order.to_owned())
        .deduplicating_on_its_key();
    let calling = tokio::spawn(async move { caller.call(call).await });
    silent
        .until_the_first_connection_is_the_silent_one()
        .await?;

    silent.past_the_bound().await?;
    let backoff = silent
        .cluster
        .until_sdk_wait_settled(waits::RESUBMISSION_BACKOFF)
        .await?;
    if backoff.asleep > 0 {
        silent
            .cluster
            .advance_clock(ReconnectBackoff::FIRST_WINDOW)
            .await?;
    }

    let completion = bounded("the call ending", GRACE, calling).await??;
    let Completion::Response(_) = completion else {
        return Err(format!("the resubmitted call ended {completion:?}").into());
    };
    silent
        .responder
        .exactly(&format!("started {order}"), 1)
        .await?;
    assert_eq!(
        Cluster::sdk_wait(waits::RPC_ATTEMPT).ended,
        1,
        "the first asking ended at the bound and by nothing else"
    );
    assert_eq!(silent.link.accepted(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unkeyed_invoke_without_a_timeout_to_a_node_that_never_answers_ends_unavailable_unknown_at_the_bound_and_is_not_submitted_again()
-> Test {
    let silent = silent_node().await?;
    let caller = silent.caller().await?;
    silent.go_silent();
    let order = "unkeyed-silent";
    let no_timeout = ostrel_sdk::Call::of(
        ostrel_contract_fixtures::example_contract::Orders::CREATE.parse()?,
        ostrel_contract_fixtures::example_contract::pb::CreateOrderRequest {
            order_id: order.to_owned(),
            sku: "A-1".to_owned(),
            quantity: 1,
        }
        .encode_to_vec(),
    )
    .request_type("acme.orders.v1.CreateOrderRequest".to_owned());
    let starting = tokio::spawn(async move { caller.start(no_timeout).await });
    silent
        .until_the_first_connection_is_the_silent_one()
        .await?;
    assert!(!starting.is_finished());

    silent.past_the_bound().await?;

    let failure = match bounded("the call ending", GRACE, starting).await?? {
        Err(failure) | Ok(Attachment::Ended(Completion::Failed(failure))) => failure,
        Ok(other) => {
            return Err(format!("a call to a node that never answered ended {other:?}").into());
        }
    };
    assert_eq!(
        (failure.code(), failure.executed()),
        (OutcomeCode::Unavailable, Executed::Unknown)
    );
    assert_eq!(
        Cluster::sdk_wait(waits::RPC_ATTEMPT).ended,
        1,
        "the first asking ended at the bound and by nothing else"
    );
    assert_eq!(
        silent.link.accepted(),
        1,
        "an unkeyed call is not submitted on another connection"
    );
    silent
        .responder
        .exactly(&format!("started {order}"), 0)
        .await?;
    Ok(())
}
