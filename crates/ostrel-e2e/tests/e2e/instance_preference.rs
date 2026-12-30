//! A call that prefers the registrations of one zone: the registrations of the zone take it, and where none of them
//! is left the others take it once the wait has passed, so a preference strands no call.
//!
//! Two nodes share a Redis. A responder of zone `a` reaches one and a responder of zone `b` the other, both serving
//! the shipping contract in group `north`; the cluster's defaults prefer zone `b` for three seconds.

use std::collections::BTreeMap;
use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::shipping_contract::{
    ShipmentsClient, ShipmentsRouteError, pb as shipping,
};
use ostrel_core::armed_waits::SESSION_CLAIM_LABEL;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ConfigOptions, InstancePreferenceOption};
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::label_number;
use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::{Client, Completion};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_shipping_with, recorded, responder_binary,
    route_call, until_call_watched,
};

const GROUP: &str = "north";
const WAIT: Duration = Duration::from_secs(3);
/// The steps that bring the clock one millisecond short of the wait: a registration that does not match must still be
/// passed over.
const STEPS_TO_JUST_BEFORE_THE_WAIT: [Duration; 2] =
    [Duration::from_secs(1), Duration::from_millis(1_999)];
const CALLS: usize = 6;

fn preferring_zone_b() -> ClusterOptions {
    let mut options = crate::support::options(2);
    options.extra = Extra {
        options: ConfigOptions {
            manual_clock: true,
            instance_preference: Some(InstancePreferenceOption {
                labels: vec![("zone".to_owned(), "b".to_owned())],
                wait: WAIT,
            }),
            ..ConfigOptions::default()
        },
        ..Extra::default()
    };
    options
}

/// A responder of group `north` in `zone`, reaching the cluster through `node`.
fn responder_of(
    cluster: &Cluster,
    node: usize,
    zone: &str,
) -> Result<ResponderProcess, Box<dyn Error>> {
    let args = ResponderArgs {
        endpoint: cluster.node(node).data_endpoint(),
        client_id: CLIENT_ID.to_owned(),
        secret: CLIENT_SECRET.to_owned(),
        group: GROUP.to_owned(),
        capacity: 8,
        drain_timeout_ms: 3_000,
        shipping: true,
        broadcast: false,
        notices: false,
        feed: false,
        token_endpoint: None,
        clock_ahead_ms: 0,
        second_group: None,
        group_label_key: None,
        instance_label: Some(("zone".to_owned(), zone.to_owned())),
    };
    Ok(ResponderProcess::start(&responder_binary(), &args)?)
}

type Routed = Result<String, ostrel_sdk::CallError<ShipmentsRouteError>>;

async fn routed(caller: &Client, parcel: &str) -> Result<Routed, Box<dyn Error>> {
    let call = ShipmentsClient::new(caller)
        .route(shipping::Parcel {
            parcel_id: parcel.to_owned(),
        })
        .target_group(GROUP.parse()?)
        .timeout(LONG_CALL);
    Ok(bounded("a routed call ending", GRACE, async { call.await })
        .await?
        .map(|label| label.number))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_prefers_zone_b_goes_to_the_registration_of_zone_b_through_the_other_node_and_falls_back_to_zone_a_once_none_is_left()
-> Test {
    let cluster = cluster_serving_shipping_with(preferring_zone_b()).await?;
    let zone_a = responder_of(&cluster, 0, "a")?;
    let mut zone_b = responder_of(&cluster, 1, "b")?;
    zone_a.until_ready(GRACE).await?;
    zone_b.until_ready(GRACE).await?;
    let caller = cluster.client_on_the_manual_clock(0).await?;

    for round in 0..CALLS {
        let parcel = format!("preferred-{round}");
        let number = routed(&caller, &parcel).await??;
        assert_eq!(number, label_number(&parcel), "{parcel}");
    }
    for round in 0..CALLS {
        zone_b
            .exactly(&format!("started preferred-{round}"), 1)
            .await?;
        zone_a
            .exactly(&format!("started preferred-{round}"), 0)
            .await?;
    }

    zone_b.kill().await?;
    let stranded = accepted(
        &caller,
        route_call("after-zone-b", LONG_CALL)?.target_group(GROUP.parse()?),
    )
    .await?;
    let stranded_id = stranded.call_id();
    let queued = until("the call queued", GRACE, || async {
        let status = recorded(&cluster, 0, stranded_id).await.ok()?;
        (status.state() == WireState::Queued).then_some(status)
    })
    .await?;
    until_call_watched(&cluster, 0, stranded_id).await?;
    assert_eq!(queued.state(), WireState::Queued);

    let mut ticks = cluster
        .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, &BTreeMap::new())
        .await?;
    for step in STEPS_TO_JUST_BEFORE_THE_WAIT {
        cluster.advance_clock(step).await?;
        ticks = cluster
            .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, &ticks)
            .await?;
        assert_eq!(
            recorded(&cluster, 0, stranded_id).await?.state(),
            WireState::Queued,
            "the Session of zone a claimed at a tick before the wait of three seconds had passed and the call is still queued"
        );
        zone_a.exactly("started after-zone-b", 0).await?;
    }

    cluster.advance_clock(cluster.poll_interval()).await?;

    let Completion::Response(_) = bounded("the call ending", GRACE, stranded.result()).await?
    else {
        return Err(
            "the call no registration of zone b was left for did not end with a response".into(),
        );
    };
    zone_a.exactly("started after-zone-b", 1).await?;
    Ok(())
}
