//! A call that was running when its op became INVALID is still cancelled by key and by id, read and attached
//! to, and a new call of the op is rejected `POLICY_INVALID`.
//!
//! A node reads the caps of its config at start. The op of the revision is valid under the caps of the first
//! nodes; a node started with a lower cap marks it INVALID, and the calls the first nodes admitted run on. The
//! cluster runs on the manual clock, which no step of the scenario moves, so no deadline, lease or token of a
//! call passes however long a node takes to start.

use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::config_options::{Caps, ConfigOptions};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::metrics;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::OpOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, CancelRequest, Executed as WireExecuted, KeySelector,
    OutcomeCode as WireCode, RejectReason as WireReason, cancel_request,
};

use crate::support::{
    TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test, accepted_call_id, attach_header_frame, cluster_with,
    create_header_frame, final_of, on_a_manual_clock, recorded, triple,
    with_tokens_out_of_reach_of_the_clock,
};

const CAP: Duration = Duration::from_secs(60);

fn longer_than_the_cap(options: &mut OpOptions) {
    options.timeout = Some("120s".to_owned());
}

fn cancel_of(selector: cancel_request::Selector) -> CancelRequest {
    CancelRequest {
        selector: Some(selector),
        reason: "the op is invalid".to_owned(),
        on_behalf_of: String::new(),
    }
}

/// Pushes, as the admin who may force it, the revision that gives `Orders/Create` a timeout above the cap the
/// last node of the scenario is started with, and waits until every node has read it.
async fn push_the_longer_timeout(cluster: &ostrel_e2e::cluster::Cluster) -> Test {
    let revised = Contract::of(example_contract::DESCRIPTOR_SET)?.with_op_options(
        "Orders",
        "Create",
        longer_than_the_cap,
    )?;
    let token = cluster.admin_token()?;
    let pushed = cluster
        .push_with(
            0,
            Some(&token),
            example_contract::PACKAGE,
            &revised.descriptor_set,
            true,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    for node in 0..2 {
        let read = cluster
            .check(node, example_contract::PACKAGE, &revised.descriptor_set)
            .await?;
        assert_eq!(read.status, 200, "node {node}: {:?}", read.body);
    }
    Ok(())
}

/// Waits until `node` has marked exactly one op invalid.
async fn until_one_op_is_invalid(cluster: &ostrel_e2e::cluster::Cluster, node: usize) -> Test {
    until("the node marking the op invalid", GRACE, || async {
        let text = cluster.node(node).metrics().await.ok()?;
        metrics::sum(&metrics::parse(&text), "ostrel_registry_invalid_ops", &[])
            .total_cmp(&1.0)
            .is_eq()
            .then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_running_when_its_op_became_invalid_is_cancelled_read_and_attached_to_and_a_new_call_is_rejected()
-> Test {
    let mut cluster =
        cluster_with(with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(2))).await?;
    let mut responder = cluster.responder(1, "warehouse", 3)?;
    responder.until_ready(GRACE).await?;
    push_the_longer_timeout(&cluster).await?;
    let raw = cluster.raw_client(0).await?;
    let by_key = Behaviour::AfterCancelled("never".to_owned()).order_id("by-key");
    let by_id = Behaviour::AfterCancelled("never".to_owned()).order_id("by-id");
    let read = Behaviour::Gate("read".to_owned()).order_id("read");
    let mut keyed = raw.invoke();
    keyed.send(create_header_frame(&by_key)).await?;
    accepted_call_id(&mut keyed).await?;
    let mut identified = raw.invoke();
    identified.send(create_header_frame(&by_id)).await?;
    let identified_id = accepted_call_id(&mut identified).await?;
    let mut read_stream = raw.invoke();
    read_stream.send(create_header_frame(&read)).await?;
    let read_id: CallId = accepted_call_id(&mut read_stream).await?;
    for order in [&by_key, &by_id, &read] {
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
    }

    let invalid = cluster
        .spawn_node_with_options(ConfigOptions {
            caps: Caps {
                max_timeout: Some(CAP),
                ..Caps::default()
            },
            manual_clock: true,
            token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
            ..ConfigOptions::default()
        })
        .await?;
    until_one_op_is_invalid(&cluster, invalid).await?;
    let hosting = cluster.raw_client(invalid).await?;

    let mut rejected = hosting.invoke();
    rejected
        .send(create_header_frame(&Behaviour::Answer.order_id("new")))
        .await?;
    let rejection = final_of(&mut rejected).await?;
    let cancelled_by_key = hosting
        .cancel(cancel_of(cancel_request::Selector::Key(KeySelector {
            op: Orders::CREATE.to_owned(),
            idempotency_key: by_key.clone(),
        })))
        .await?;
    let cancelled_by_id = hosting
        .cancel(cancel_of(cancel_request::Selector::CallId(
            identified_id.to_string(),
        )))
        .await?;
    let reading = recorded(&cluster, invalid, read_id).await?;
    let mut attaching = hosting.attach();
    attaching.send(attach_header_frame(read_id)).await?;
    let attached = accepted_call_id(&mut attaching).await?;
    responder.release("read").await?;
    let attached_final = final_of(&mut attaching).await?;
    let keyed_final = final_of(&mut keyed).await?;
    let identified_final = final_of(&mut identified).await?;

    let outcome = rejection
        .outcome
        .as_ref()
        .ok_or("the rejection has no outcome")?;
    assert_eq!(
        (outcome.code(), outcome.executed(), outcome.reject_reason()),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::PolicyInvalid
        ),
        "a new call of an op that is invalid"
    );
    for answer in [&cancelled_by_key, &cancelled_by_id] {
        let status = answer
            .status
            .as_ref()
            .ok_or("the cancel answered no status")?;
        assert!(
            status.cancel_requested,
            "the cancel reached the call: {status:?}"
        );
    }
    assert_eq!(reading.state(), WireState::Running);
    assert_eq!(attached, read_id);
    assert_eq!(
        triple(attached_final.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    for ended in [&keyed_final, &identified_final] {
        assert_eq!(
            triple(ended.outcome.as_ref().ok_or("no outcome")?),
            (WireCode::Cancelled, WireExecuted::Unknown, "")
        );
    }
    Ok(())
}
