//! One op in two registrations of one responder process, and the signal that the node holds them.
//!
//! The responder serves `Shipments/Route`, an op a caller targets at a group, in two groups at once, and says
//! which group each handler ran in: the orders contract has no op a caller can target.

use std::error::Error;

use ostrel_contract_fixtures::shipping_contract::{
    ShipmentsClient, ShipmentsRouteError, pb as shipping,
};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Timing};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::{ReadyError, ResponderProcess};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, label_number};
use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::{CallError, CancelReason, Client, Completion};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, cluster_serving_shipping,
    cluster_serving_shipping_with, options, recorded, responder_binary, route_call,
};

const NORTH: &str = "north";
const SOUTH: &str = "south";

/// The registrations of the responder: orders, invoices, and shipping in two groups.
const REGISTRATIONS: usize = 4;

/// Calls to each group: a build that picks a registration at random passes all of them once in `2^(2 * ROUNDS)`.
const ROUTED_ROUNDS: usize = 6;

fn two_groups(endpoint: &str, token_endpoint: Option<String>, capacity: u32) -> ResponderArgs {
    ResponderArgs {
        instance_label: None,
        endpoint: endpoint.to_owned(),
        client_id: CLIENT_ID.to_owned(),
        secret: CLIENT_SECRET.to_owned(),
        group: NORTH.to_owned(),
        capacity,
        drain_timeout_ms: 3_000,
        shipping: true,
        broadcast: false,
        notices: false,
        feed: false,
        token_endpoint,
        clock_ahead_ms: 0,
        second_group: Some(SOUTH.to_owned()),
        group_label_key: None,
    }
}

/// The responder of two groups whose registrations of the shipping contract each declare the label `zone` with
/// the name of their group: one label key, two values, in one Session.
fn zoned(cluster: &Cluster, capacity: u32) -> Result<ResponderProcess, Box<dyn Error>> {
    let args = ResponderArgs {
        group_label_key: Some("zone".to_owned()),
        ..two_groups(&cluster.node(0).data_endpoint(), None, capacity)
    };
    Ok(ResponderProcess::start(&responder_binary(), &args)?)
}

fn start(cluster: &Cluster, capacity: u32) -> Result<ResponderProcess, Box<dyn Error>> {
    let args = two_groups(&cluster.node(0).data_endpoint(), None, capacity);
    Ok(ResponderProcess::start(&responder_binary(), &args)?)
}

type Routed = Result<String, CallError<ShipmentsRouteError>>;

async fn routed(caller: &Client, parcel: &str, group: &str) -> Result<Routed, Box<dyn Error>> {
    let call = ShipmentsClient::new(caller)
        .route(shipping::Parcel {
            parcel_id: parcel.to_owned(),
        })
        .target_group(group.parse()?)
        .timeout(LONG_CALL);
    Ok(bounded("a routed call ending", GRACE, async { call.await })
        .await?
        .map(|label| label.number))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_targeted_at_a_group_is_served_by_the_handler_of_the_registration_of_that_group()
-> Test {
    let cluster = cluster_serving_shipping(1).await?;
    let responder = start(&cluster, 2)?;
    responder.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;

    for round in 0..ROUTED_ROUNDS {
        let (to_north, to_south) = (format!("to-north-{round}"), format!("to-south-{round}"));

        let north = routed(&caller, &to_north, NORTH).await??;
        let south = routed(&caller, &to_south, SOUTH).await??;

        assert_eq!(north, label_number(&to_north));
        assert_eq!(south, label_number(&to_south));
        responder
            .exactly(&format!("started {to_north} @north"), 1)
            .await?;
        responder
            .exactly(&format!("started {to_south} @south"), 1)
            .await?;
        responder
            .exactly(&format!("started {to_north} @south"), 0)
            .await?;
        responder
            .exactly(&format!("started {to_south} @north"), 0)
            .await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_registrations_of_one_responder_that_declare_one_label_key_with_two_values_are_held_and_each_serves_the_calls_of_its_group()
-> Test {
    let cluster = cluster_serving_shipping(1).await?;
    let responder = zoned(&cluster, 2)?;
    responder.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;

    let north = routed(&caller, "to-north-zoned", NORTH).await??;
    let south = routed(&caller, "to-south-zoned", SOUTH).await??;

    assert_eq!(north, label_number("to-north-zoned"));
    assert_eq!(south, label_number("to-south-zoned"));
    responder
        .exactly("started to-north-zoned @north", 1)
        .await?;
    responder
        .exactly("started to-south-zoned @south", 1)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn each_registration_of_one_op_spends_its_own_credit() -> Test {
    let cluster = cluster_serving_shipping(1).await?;
    let mut responder = start(&cluster, 1)?;
    responder.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;
    let held = Behaviour::Gate("hold-north".to_owned()).order_id("held");
    let holding = {
        let caller = caller.clone();
        let held = held.clone();
        tokio::spawn(async move {
            routed(&caller, &held, NORTH)
                .await
                .map(|routed| routed.map_err(|failed| failed.to_string()))
                .map_err(|unusable| unusable.to_string())
        })
    };
    responder
        .event(
            "the handler of north holding its only credit",
            &format!("started {held} @north"),
            GRACE,
        )
        .await?;

    let second = accepted(
        &caller,
        route_call("second-north", LONG_CALL)?.target_group(NORTH.parse()?),
    )
    .await?;
    let second_id = second.call_id();
    let queued = until("the second call to north queued", GRACE, || async {
        let status = recorded(&cluster, 0, second_id).await.ok()?;
        (status.state() != WireState::Admitted).then_some(status)
    })
    .await?;

    let south = routed(&caller, "to-south", SOUTH).await??;

    assert_eq!(queued.state(), WireState::Queued);
    assert_eq!(south, label_number("to-south"));
    responder.exactly("started to-south @south", 1).await?;
    responder.exactly("started second-north @north", 0).await?;
    responder.release("hold-north").await?;
    let Completion::Response(_) = bounded("the second call ending", GRACE, second.result()).await?
    else {
        return Err("the queued call to north did not end with a response".into());
    };
    responder.exactly("started second-north @north", 1).await?;
    assert_eq!(
        bounded("the held call ending", GRACE, holding).await??,
        Ok(Ok(label_number(&held)))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_of_a_call_the_second_registration_claimed_stops_its_handler_long_before_a_heartbeat()
-> Test {
    let rare_heartbeats = ClusterOptions {
        timing: Timing {
            heartbeat_interval: std::time::Duration::from_mins(5),
            lease_ttl: std::time::Duration::from_mins(15),
            ..Timing::default()
        },
        ..options(1)
    };
    let cluster = cluster_serving_shipping_with(rare_heartbeats).await?;
    let mut responder = start(&cluster, 2)?;
    responder.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;
    let parcel = Behaviour::AfterCancelled("never".to_owned()).order_id("south-cancel");
    let handle = accepted(
        &caller,
        route_call(&parcel, LONG_CALL)?.target_group(SOUTH.parse()?),
    )
    .await?;
    responder
        .event(
            "the handler of south starting",
            &format!("started {parcel} @south"),
            GRACE,
        )
        .await?;

    bounded(
        "the cancel answered",
        GRACE,
        handle.cancel(CancelReason::try_from("done with it".to_owned())?),
    )
    .await??;

    responder
        .event(
            "the handler of south seeing the cancel",
            &format!("cancelled {parcel} @south"),
            GRACE,
        )
        .await?;
    responder
        .exactly(&format!("cancelled {parcel} @north"), 0)
        .await?;
    responder.release("never").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_registration_the_node_refuses_is_never_ready_and_says_why() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let responder = start(&cluster, 2)?;

    let ready = responder.until_ready(GRACE).await;

    let Err(ReadyError::Refused { reason, .. }) = ready else {
        return Err(format!("a responder the node refuses was {ready:?}").into());
    };
    assert_eq!(
        reason,
        "the node refused the registration of `acme.shipping.v1` in the group `north` NOT_FOUND: this node serves no revision of acme.shipping.v1"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_session_could_not_be_opened_before_the_node_answered_is_ready_on_the_next_session()
-> Test {
    let cluster = cluster_serving_shipping(1).await?;
    let proxy = Proxy::start(vec![cluster.data_address(0)]).await?;
    proxy.hold().await;
    let args = two_groups(
        &proxy.endpoint(),
        Some(format!("{}/oauth2/token", cluster.node(0).data_endpoint())),
        2,
    );
    let responder = ResponderProcess::start(&responder_binary(), &args)?;
    until("the first session held", GRACE, || async {
        (proxy.held_commands() >= 1).then_some(())
    })
    .await?;

    proxy.cut_connections();

    until("the responder opening a second session", GRACE, || async {
        (proxy.accepted() >= 2).then_some(())
    })
    .await?;
    proxy.release();
    responder.until_ready(GRACE).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_session_broke_after_it_registered_and_before_the_node_answered_is_ready_on_the_next_session()
-> Test {
    let cluster = cluster_serving_shipping(1).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    for _registration in 0..REGISTRATIONS {
        relay.swallow_next(Rpc::Session, Direction::ToClient, "Registered")?;
    }
    let args = two_groups(
        &cutter.endpoint(),
        Some(format!("{}/oauth2/token", cluster.node(0).data_endpoint())),
        2,
    );
    let responder = ResponderProcess::start(&responder_binary(), &args)?;
    relay
        .until_count(
            "every answer of the node to the registrations dropped",
            Rpc::Session,
            Direction::ToClient,
            "Registered",
            REGISTRATIONS,
            GRACE,
        )
        .await?;

    cutter.cut_connections();

    responder.until_ready(GRACE).await?;
    assert_eq!(
        relay.swallowed(Rpc::Session, Direction::ToClient, "Registered")?,
        REGISTRATIONS
    );
    Ok(())
}
