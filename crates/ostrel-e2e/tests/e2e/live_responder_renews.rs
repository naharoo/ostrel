//! A responder that stays up keeps its registration, and its credits, however far the cluster's clock is moved:
//! its heartbeat renews the lease on real time, and the lease only ends for a responder that stopped.

use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::wait::{GRACE, bounded, until};

use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_with, create_call, retry_policy, retrying,
};

const GROUP: &str = "warehouse";
const CAPACITY: u32 = 2;

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_served_a_call_and_stays_up_keeps_its_registration_with_all_its_credits_past_two_leases()
-> Test {
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let responder = cluster.responder(0, GROUP, CAPACITY)?;
    let client = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let call = accepted(&client, create_call("served", LONGEST_CALL)?).await?;
    bounded("the call ending", GRACE, call.result()).await?;

    for _ in 0..4 {
        cluster
            .advance_clock_renewing(LEASE_TTL / 2, Orders::CREATE, 1)
            .await?;
    }

    until(
        "the registration advertising its whole capacity",
        GRACE,
        || async {
            let listed = cluster.redis.registrations(Orders::CREATE).await.ok()?;
            matches!(listed.as_slice(), [only] if only.credits == u64::from(CAPACITY)).then_some(())
        },
    )
    .await?;
    assert!(
        responder.liveness().is_running(),
        "the responder never stopped"
    );
    Ok(())
}
