//! Joining a call that has already ended: the node answers the branches it owes and the final frame, never an
//! `Accepted`, and the SDK reads that as how the call ended. A call has ended once the first caller read its
//! outcome, which is what orders every scenario here, never time.

use std::error::Error;

use ostrel_contract_fixtures::broadcast_contract::{Notices, pb};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number, receipt_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{CallState as WireState, CallStatus};
use ostrel_sdk::{
    Attachment, BranchResult, BroadcastAttachment, Call, CallTimeout, Client, Collected,
    Completion, Executed, OutcomeCode,
};
use prost::Message as _;

use crate::broadcast::{Responders, cluster_of_groups};
use crate::support::{LONG_CALL, Test, accepted, cluster_serving_contracts, issue_call, recorded};

const GROUPS: [&str; 3] = ["east", "north", "south"];

/// A Broadcast that ended, and what a caller that joins it is told.
struct Finished {
    _cluster: Cluster,
    _responders: Responders,
    joining: Client,
    call_id: CallId,
    notice: String,
    first: Collected,
    status: CallStatus,
}

fn announce(notice: &str) -> Result<Call, Box<dyn Error>> {
    Ok(Call::of(
        Notices::ANNOUNCE.parse()?,
        pb::Notice {
            notice_id: notice.to_owned(),
        }
        .encode_to_vec(),
    )
    .request_type("acme.broadcast.v1.Notice".to_owned())
    .timeout(CallTimeout::try_from(LONG_CALL)?))
}

/// Runs the Broadcast the notice scripts to its end, read by its first caller, and reads what the cluster
/// recorded of it.
async fn finished_broadcast(notice: &str) -> Result<Finished, Box<dyn Error>> {
    let (cluster, responders) = cluster_of_groups(&GROUPS).await?;
    let caller = cluster.client(0).await?;
    let joining = cluster.client(1).await?;
    let handle = caller.start_broadcast(announce(notice)?).await?;
    let call_id = handle.call_id();
    let first = bounded("the Broadcast ending", GRACE, handle.collect()).await?;
    let status = recorded(&cluster, 2, call_id).await?;
    Ok(Finished {
        _cluster: cluster,
        _responders: responders,
        joining,
        call_id,
        notice: notice.to_owned(),
        first,
        status,
    })
}

/// What a completion is worth in an assertion, exactly.
fn shown(completion: &Completion) -> Result<String, Box<dyn Error>> {
    Ok(match completion {
        Completion::Response(payload) => {
            format!(
                "response {}",
                pb::Receipt::decode(payload.as_slice())?.number
            )
        }
        Completion::Declared(error) => format!("declared {}", error.type_name()),
        Completion::Failed(failure) => format!(
            "failed {:?} {:?} {}",
            failure.code(),
            failure.executed(),
            failure.detail_code()
        ),
    })
}

fn branches_shown(branches: &[BranchResult]) -> Result<Vec<(String, String)>, Box<dyn Error>> {
    branches
        .iter()
        .map(|branch| Ok((branch.group().to_owned(), shown(branch.completion())?)))
        .collect()
}

fn groups_of_status(status: &CallStatus) -> Vec<String> {
    status
        .branches
        .iter()
        .map(|branch| branch.group.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_broadcast_that_every_group_answered_is_attached_to_and_answers_every_branch_in_the_order_of_its_final_frame()
-> Test {
    let finished = finished_broadcast(&Behaviour::Answer.order_id("finished-all")).await?;

    let attachment = bounded(
        "the attach answering",
        GRACE,
        finished.joining.attach_broadcast(finished.call_id, None),
    )
    .await??;

    let BroadcastAttachment::Ended(ended) = attachment else {
        return Err(format!("a finished Broadcast was answered {attachment:?}").into());
    };
    assert_eq!(finished.status.state(), WireState::Completed);
    let in_final_order = groups_of_status(&finished.status);
    let mut sorted_groups = in_final_order.clone();
    sorted_groups.sort();
    assert_eq!(sorted_groups, GROUPS, "one branch for each group");
    assert_eq!(
        ended
            .branches()
            .iter()
            .map(BranchResult::group)
            .collect::<Vec<_>>(),
        in_final_order,
        "the branches of the final frame, in its order"
    );
    let expected: Vec<(String, String)> = in_final_order
        .iter()
        .map(|group| {
            (
                group.clone(),
                format!("response {}", receipt_number(&finished.notice)),
            )
        })
        .collect();
    assert_eq!(branches_shown(ended.branches())?, expected);
    assert_eq!(
        branches_shown(finished.first.branches())?,
        expected,
        "what the first caller read"
    );
    assert_eq!(
        ended.outcome(),
        finished.first.outcome(),
        "the outcome of the call is the one the first caller read"
    );
    assert_eq!(
        ended.outcome(),
        &Completion::Response(finished.status.payload.clone()),
        "the response the call was decided with"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_broadcast_is_attached_to_without_its_branches_and_answers_its_outcome() -> Test
{
    let finished = finished_broadcast(&Behaviour::Answer.order_id("finished-outcome")).await?;

    let attachment = bounded(
        "the attach answering",
        GRACE,
        finished.joining.attach(finished.call_id, None),
    )
    .await??;

    let Attachment::Ended(completion) = attachment else {
        return Err(format!("a finished Broadcast was answered {attachment:?}").into());
    };
    assert_eq!(&completion, finished.first.outcome());
    assert_eq!(
        completion,
        Completion::Response(finished.status.payload.clone())
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_broadcast_with_a_failed_branch_is_attached_to_and_answers_the_incomplete_outcome_with_every_branch()
-> Test {
    let notice = Behaviour::by_group(
        "finished-incomplete",
        &[("south", &Behaviour::Panic("south-broke".to_owned()))],
    );
    let finished = finished_broadcast(&notice).await?;

    let attachment = bounded(
        "the attach answering",
        GRACE,
        finished.joining.attach_broadcast(finished.call_id, None),
    )
    .await??;

    let BroadcastAttachment::Ended(ended) = attachment else {
        return Err(format!("a finished Broadcast was answered {attachment:?}").into());
    };
    let Completion::Failed(failure) = ended.outcome() else {
        return Err(format!("the call ended {:?}", ended.outcome()).into());
    };
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Incomplete, Executed::Yes, "")
    );
    let in_final_order = groups_of_status(&finished.status);
    let expected: Vec<(String, String)> = in_final_order
        .iter()
        .map(|group| {
            let shown = if group == "south" {
                "failed ResponderFailed Unknown ".to_owned()
            } else {
                format!("response {}", receipt_number(&notice))
            };
            (group.clone(), shown)
        })
        .collect();
    assert_eq!(branches_shown(ended.branches())?, expected);
    assert_eq!(branches_shown(finished.first.branches())?, expected);
    assert_eq!(shown(ended.outcome())?, shown(finished.first.outcome())?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_call_of_one_responder_is_attached_to_and_answers_its_outcome() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    let joining = cluster.client(2).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Answer.order_id("finished-unicast");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    let first = bounded("the call ending", GRACE, handle.result()).await?;
    assert_eq!(
        crate::support::invoice_of(first)?,
        invoice_number(&order),
        "the first caller read the outcome"
    );

    let attachment =
        bounded("the attach answering", GRACE, joining.attach(call_id, None)).await??;

    let Attachment::Ended(completion) = attachment else {
        return Err(format!("a finished call was answered {attachment:?}").into());
    };
    assert_eq!(
        crate::support::invoice_of(completion)?,
        invoice_number(&order)
    );
    Ok(())
}
