//! A Broadcast goes to every group with a live registration, one branch each, and ends as its collect policy
//! decides. What each branch did is read from what the handlers of each group recorded, and what the caller is
//! told from the `Final` frame of its stream and from `GetCall`.
//!
//! The ops of the fanout contract are called with raw frames, since the generator writes no stub for a
//! Broadcast. A notice id scripts a behaviour for each group, so that the branches of one call differ.

use std::error::Error;
use std::time::Duration;

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::warehouse::{Behaviour, receipt_number};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, CallHeader, CallState as WireState, Executed as WireExecuted, Final,
    InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode, invoke_client_frame,
};
use ostrel_testkit::fanout_contract::{Notices, pb};
use prost::Message as _;

use crate::support::{
    Test, accepted_call_id, cluster_serving_fanout_with, final_of, options, recorded, triple,
    until_groups_serve,
};

const CALL_TIMEOUT: Duration = Duration::from_secs(30);

struct RawCall {
    _client: RawClient,
    stream: RawStream<InvokeClientFrame, InvokeServerFrame>,
    call_id: CallId,
}

/// Sends a Broadcast of `op` with the notice `notice_id` the way a raw caller does, and answers once the node
/// accepted it.
async fn raw_notice(
    cluster: &Cluster,
    op: &str,
    notice_id: &str,
    timeout: Duration,
) -> Result<RawCall, Box<dyn Error>> {
    let client = cluster.raw_client(0).await?;
    let mut stream = client.invoke();
    let request = pb::Notice {
        notice_id: notice_id.to_owned(),
    };
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.fanout.v1.Notice".to_owned(),
        ..call_header(op, request.encode_to_vec())
    };
    stream
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        })
        .await?;
    let call_id = accepted_call_id(&mut stream).await?;
    Ok(RawCall {
        _client: client,
        stream,
        call_id,
    })
}

/// The group, the code, what was executed, the detail code and the attempts of each branch, in the order of the
/// dispatch.
fn branches_of(
    branches: &[BranchResult],
) -> Result<Vec<(String, WireCode, WireExecuted, String, u32)>, Box<dyn Error>> {
    branches
        .iter()
        .map(|branch| {
            let outcome = branch.outcome.as_ref().ok_or("a branch has no outcome")?;
            Ok((
                branch.group.clone(),
                outcome.code(),
                outcome.executed(),
                outcome.detail_code.clone(),
                outcome.attempts,
            ))
        })
        .collect()
}

fn receipt_of(branch: &BranchResult) -> Result<String, Box<dyn Error>> {
    Ok(pb::Receipt::decode(branch.payload.as_slice())?.number)
}

async fn cluster_of_groups(
    groups: &[&str],
    op: &str,
) -> Result<
    (
        Cluster,
        Vec<ostrel_e2e::responder_process::ResponderProcess>,
    ),
    Box<dyn Error>,
> {
    let cluster = cluster_serving_fanout_with(options(groups.len() + 1)).await?;
    let mut responders = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        responders.push(cluster.fanout_responder(index + 1, group, 2)?);
    }
    until_groups_serve(&cluster, op, groups).await?;
    Ok((cluster, responders))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_all_broadcast_whose_every_branch_answers_ends_ok_with_one_branch_per_group() -> Test {
    let (cluster, responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::ANNOUNCE).await?;
    let notice = Behaviour::Answer.order_id("all-answer");

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let done: Final = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 3);
    assert_eq!(
        branches_of(&done.branches)?,
        ["east", "north", "south"]
            .map(|group| (
                group.to_owned(),
                WireCode::Ok,
                WireExecuted::Yes,
                String::new(),
                1
            ))
            .to_vec()
    );
    for branch in &done.branches {
        assert_eq!(receipt_of(branch)?, receipt_number(&notice));
    }
    for responder in &responders {
        assert_eq!(responder.count(&format!("started {notice}")), 1);
    }
    let status = recorded(&cluster, 0, call.call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(status.branches, done.branches);
    Ok(())
}
