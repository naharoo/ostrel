//! A group serves an op with a Responder that was killed while its registration is still inside its lease,
//! beside one that lives: a call of the op reaches the live Responder.

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::Completion;
use ostrel_testkit::example_contract::Orders;

use crate::quotas::{quota_options, rate_quota, slots_quota};
use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_with, move_call, options, until_groups_serve,
};

const CALLS: usize = 8;

fn unquoted() -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: LEASE_TTL,
            ..Timing::default()
        },
        ..options(1)
    }
}

/// One group serves the op, with a Responder that was killed and one that lives. The killed one spent its
/// only credit on a call it was still holding when it died, so it cannot claim whatever the node has yet
/// noticed of its Session, and every call of the op has no group but the one that holds its registration.
async fn every_call_reaches_a_live_responder(cluster_options: ClusterOptions) -> Test {
    let cluster = cluster_with(cluster_options).await?;
    let mut killed = cluster.responder(0, "warehouse", 1)?;
    until_groups_serve(&cluster, Orders::MOVE, &["warehouse"]).await?;
    let caller = cluster.client(0).await?;
    let gate = Behaviour::Gate("never-released".to_owned());
    let _held = accepted(&caller, move_call(&gate, "dead-holder", LONGEST_CALL)?).await?;
    killed
        .event(
            "the handler starting",
            &format!("started {}", gate.order_id("dead-holder")),
            GRACE,
        )
        .await?;
    let _alive = cluster.responder(0, "warehouse", 2)?;
    cluster.until_credits_advertised(Orders::MOVE, 2).await?;
    killed.kill().await?;

    let mut completions = Vec::new();
    for index in 0..CALLS {
        let handle = accepted(
            &caller,
            move_call(&Behaviour::Answer, &format!("dead-{index}"), LONGEST_CALL)?,
        )
        .await?;
        let completion = bounded("the call ending", GRACE, handle.result()).await?;
        completions.push(matches!(completion, Completion::Response(_)));
    }

    assert_eq!(completions, vec![true; CALLS]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_reaches_the_live_responder_of_a_group_whose_other_registration_is_of_a_killed_one_in_its_lease()
-> Test {
    every_call_reaches_a_live_responder(unquoted()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_call_under_an_exact_rate_and_an_exact_slot_quota_reaches_a_live_responder() -> Test
{
    let quotas = format!(
        "{}{}",
        rate_quota("moves-rate", Orders::MOVE, 1000.0, 1000, "exact"),
        slots_quota("moves-slots", Orders::MOVE, 100)
    );
    every_call_reaches_a_live_responder(quota_options(1, &quotas, ConfigOptions::default())).await
}
