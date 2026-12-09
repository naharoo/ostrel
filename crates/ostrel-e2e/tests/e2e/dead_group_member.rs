//! Two groups serve one op that any group may take, and a Responder of one of them was killed while its
//! registration is still inside its lease: a call reaches a live Responder.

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

async fn every_call_reaches_a_live_responder(cluster_options: ClusterOptions) -> Test {
    let cluster = cluster_with(cluster_options).await?;
    let mut killed = cluster.responder(0, "warehouse", 1)?;
    let _alive = cluster.responder(0, "warehouse", 1)?;
    until_groups_serve(&cluster, Orders::MOVE, &["warehouse"]).await?;
    killed.kill().await?;
    let _mover = cluster.responder(0, "mover", 1)?;
    until_groups_serve(&cluster, Orders::MOVE, &["mover", "warehouse"]).await?;
    let caller = cluster.client(0).await?;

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
async fn a_call_of_an_op_two_groups_serve_reaches_a_live_responder_while_the_registration_of_a_killed_one_is_in_its_lease()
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
