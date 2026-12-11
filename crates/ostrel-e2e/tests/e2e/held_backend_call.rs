//! A call of the Backend that a node holds is one call among the node's: the admission of one call that the
//! Backend never answers leaves the node admitting, running and ending the calls that come after it.

use ostrel_e2e::interference::Interventions;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::Completion;

use crate::support::{
    LONGEST_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

const NODES: usize = 2;
const HELD_NODE: usize = 0;
const RESPONDER_NODE: usize = 1;

#[tokio::test(flavor = "multi_thread")]
async fn the_admission_of_a_call_the_backend_never_answers_does_not_hold_the_admission_of_the_next_call()
-> Test {
    let mut options = on_a_manual_clock(NODES);
    options.extra.interference = true;
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster
        .nodes
        .get(HELD_NODE)
        .ok_or("the held node is no node")?
        .launch_token()
        .to_owned();
    let responder = cluster.responder(RESPONDER_NODE, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let caller = cluster.client(HELD_NODE).await?;
    let held_order = Behaviour::Answer.order_id("held-admission");
    let passing_order = Behaviour::Answer.order_id("passing-admission");
    let held_line = interventions.hold_next(&launch, "admit")?;
    let held_call = create_call(&held_order, LONGEST_CALL)?;
    let held_caller = caller.clone();
    let held = tokio::spawn(async move { held_caller.start(held_call).await.map(|_| ()) });
    interventions
        .until_acknowledged(&launch, &held_line)
        .await?;

    let passing = accepted(&caller, create_call(&passing_order, LONGEST_CALL)?).await?;
    let ended = bounded("the passing call ending", GRACE, passing.result()).await?;

    assert!(
        matches!(ended, Completion::Response(_)),
        "the call that came after the held admission ended as {ended:?}"
    );
    assert!(
        !held.is_finished(),
        "the held admission answered although the Backend never did"
    );
    responder
        .exactly(&format!("started {passing_order}"), 1)
        .await?;
    responder
        .exactly(&format!("started {held_order}"), 0)
        .await?;
    held.abort();
    Ok(())
}
