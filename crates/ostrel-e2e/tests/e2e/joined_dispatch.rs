//! A caller that joins a call in flight through its idempotency key reads the call as it was admitted, whatever
//! dispatch a later revision of the contract gave the op: a Broadcast is not read as a unicast call.

use std::error::Error;

use ostrel_contract_fixtures::broadcast_contract::{DESCRIPTOR_SET, Notices, PACKAGE};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::raw_client::{RawClient, RawStream};
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode,
};
use ostrel_gateway_proto::ostrel::{Dispatch, GroupSelection, OpOptions, group_selection};

use crate::broadcast::{cluster_of_groups, cluster_of_groups_with, notice_header, until_started};
use crate::support::{Test, accepted_frame, broadcast_final_of, final_of, options, triple};

const GROUPS: [&str; 2] = ["east", "north"];

struct Admitted {
    _client: RawClient,
    stream: RawStream<InvokeClientFrame, InvokeServerFrame>,
    call_id: CallId,
    attached: bool,
    revision: u32,
}

async fn admitted(
    cluster: &ostrel_e2e::cluster::Cluster,
    notice: &str,
) -> Result<Admitted, Box<dyn Error>> {
    let client = cluster.raw_client(0).await?;
    let mut stream = client.invoke();
    stream
        .send(notice_header(
            Notices::REPLICATE,
            notice,
            ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES,
        )?)
        .await?;
    let accepted = accepted_frame(&mut stream).await?;
    Ok(Admitted {
        _client: client,
        stream,
        call_id: accepted.call_id.parse()?,
        attached: accepted.attached,
        revision: accepted.revision,
    })
}

/// Pushes `revision` as the admin, who may force a breaking change (the dispatch of an op is one), and waits
/// until every node has read it, as `Cluster::push_everywhere` does for a revision that breaks nothing.
async fn forced_everywhere(
    cluster: &ostrel_e2e::cluster::Cluster,
    revision: &Contract,
) -> Result<(), Box<dyn Error>> {
    let token = cluster.admin_token()?;
    let pushed = cluster
        .push_with(0, Some(&token), PACKAGE, &revision.descriptor_set, true)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    for node in 0..cluster.nodes.len() {
        let read = cluster
            .check(node, PACKAGE, &revision.descriptor_set)
            .await?;
        assert_eq!(read.status, 200, "node {node}: {:?}", read.body);
    }
    Ok(())
}

fn unicast_to_east(options: &mut OpOptions) {
    options.dispatch = Dispatch::Unicast.into();
    options.group_selection = Some(GroupSelection {
        prefer_instance_labels: std::collections::HashMap::new(),
        prefer_instance_wait: None,
        mode: group_selection::Mode::Preferred.into(),
        preferred: vec!["east".to_owned()],
        target: None,
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_joins_a_broadcast_as_a_broadcast_though_the_op_became_a_unicast_call() -> Test
{
    let (cluster, mut responders) = cluster_of_groups(&GROUPS).await?;
    let unicast =
        Contract::of(DESCRIPTOR_SET)?.with_op_options("Notices", "Replicate", unicast_to_east)?;
    let notice = Behaviour::Gate("held".to_owned()).order_id("joined-broadcast");
    let mut first = admitted(&cluster, &notice).await?;
    until_started(&responders, &notice).await?;

    forced_everywhere(&cluster, &unicast).await?;
    let mut second = admitted(&cluster, &notice).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    let first_final = broadcast_final_of(&mut first.stream).await?;
    let second_final = broadcast_final_of(&mut second.stream).await?;

    assert_eq!(
        (first.attached, second.attached, second.call_id),
        (false, true, first.call_id)
    );
    assert_eq!(
        second.revision, first.revision,
        "the duplicate is told the revision of the call it joined, not the one that made the op a unicast call"
    );
    assert_eq!(second_final, first_final);
    let outcome = first_final.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(triple(outcome).0, WireCode::Ok, "{outcome:?}");
    let mut groups: Vec<&str> = first_final
        .branches
        .iter()
        .map(|branch| branch.group.as_str())
        .collect();
    groups.sort_unstable();
    assert_eq!(groups, GROUPS, "one branch for each group of the Broadcast");
    for responder in &responders {
        responder.exactly(&format!("started {notice}"), 1).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_joins_a_unicast_call_as_a_unicast_call_though_the_op_became_a_broadcast()
-> Test {
    let mut with_interference = options(GROUPS.len() + 1);
    with_interference.extra.interference = true;
    let (cluster, mut responders) = cluster_of_groups_with(with_interference, &GROUPS).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster
        .nodes
        .first()
        .ok_or("the cluster has no node")?
        .launch_token()
        .to_owned();
    let unicast =
        Contract::of(DESCRIPTOR_SET)?.with_op_options("Notices", "Replicate", unicast_to_east)?;
    forced_everywhere(&cluster, &unicast).await?;
    let notice = Behaviour::Gate("held".to_owned()).order_id("joined-unicast");
    let mut first = admitted(&cluster, &notice).await?;
    responders[0]
        .event("the call starting", &format!("started {notice}"), GRACE)
        .await?;

    forced_everywhere(&cluster, &Contract::of(DESCRIPTOR_SET)?).await?;
    interventions.hold(&launch, "branch_results")?;
    let mut second = admitted(&cluster, &notice).await?;
    responders[0].release("held").await?;
    let first_final = final_of(&mut first.stream).await?;
    let second_final = final_of(&mut second.stream).await?;

    assert_eq!(
        (first.attached, second.attached, second.call_id),
        (false, true, first.call_id)
    );
    assert_eq!(second_final, first_final);
    let outcome = first_final.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(triple(outcome).0, WireCode::Ok, "{outcome:?}");
    assert_eq!(
        first_final.branches,
        Vec::new(),
        "a unicast call has no branch"
    );
    responders[0]
        .exactly(&format!("started {notice}"), 1)
        .await?;
    responders[1]
        .exactly(&format!("started {notice}"), 0)
        .await?;

    let broadcast = Behaviour::Answer.order_id("read-as-a-broadcast");
    let _read = admitted(&cluster, &broadcast).await?;
    interventions
        .until_acknowledged(&launch, "held branch_results")
        .await?;
    Ok(())
}
