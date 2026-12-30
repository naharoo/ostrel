//! The seven acceptance criteria of the first milestone. The sixth, that the Backend conformance suite
//! passes on both Backends, is `just conformance`, which `just ci` runs before this suite.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::{CancelReason, Completion, Executed, OutcomeCode};
use prost::Message as _;
use prost_types::FileDescriptorSet;

use crate::support::{
    BILLING_PACKAGE, LONGEST_CALL, Test, accepted, cluster_serving_contracts, cluster_with,
    dispatches_of, failed, invoice_of, issue_call, move_call, on_a_manual_clock, options, recorded,
    triple, until_call_watched, until_the_responder_served,
};

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
/// The deadline of the calls that must outlive a node: long enough that no handler of a scenario comes near it.
const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
/// How far short of the lease of a killed responder the clock stops first: more than any real time the
/// scenario can take (every wait of it is bounded by `GRACE`, ten seconds), so the lease has not run out then.
const SHORT_OF_THE_LEASE: Duration = Duration::from_mins(5);

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_on_one_node_reaches_a_responder_on_another_node_through_redis() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    let completion = caller.call(issue_call("o-1", CALL_TIMEOUT)?).await;

    assert_eq!(invoice_of(completion)?, invoice_number("o-1"));
    responder.exactly("started o-1", 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_node_was_killed_still_delivers_its_result_by_attaching_through_another_node()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut cluster = cluster;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-2");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_node_was_killed_resumes_on_another_node_and_delivers_its_result() -> Test
{
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-3");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[1].kill().await?;
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_responder_process_ends_its_call_responder_lost_within_a_lease_and_a_reaper_interval()
-> Test {
    let cluster = cluster_with(crate::support::with_tokens_out_of_reach_of_the_clock(
        on_a_manual_clock(3),
    ))
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Hang.order_id("o-4");
    let handle = accepted(&caller, issue_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let Timing {
        lease_ttl,
        reaper_interval,
        ..
    } = cluster.timing();

    let session = cluster
        .session_serving(Invoices::ISSUE, "warehouse")
        .await?;
    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    let first_move = lease_ttl
        .checked_sub(SHORT_OF_THE_LEASE)
        .ok_or("the lease is shorter than the margin the clock stops short of it by")?;
    cluster.advance_clock(first_move).await?;
    cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster
        .advance_clock(SHORT_OF_THE_LEASE + reaper_interval)
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        before.outcome.as_ref().map(triple),
        None,
        "a call whose responder died is still running short of the lease, after the reaper passed over it twice"
    );
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::ResponderLost, Executed::Unknown, "")
    );
    let dispatches_before = dispatches_of(&cluster, 2).await?;
    let replacement = cluster.responder(2, "warehouse", 4)?;
    replacement.until_ready(GRACE).await?;
    until_the_responder_served(
        &cluster,
        2,
        dispatches_before,
        &caller,
        issue_call(&Behaviour::Answer.order_id("after-the-loss"), LONGEST_CALL)?,
    )
    .await?;
    replacement.exactly(&format!("started {order}"), 0).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_cancelled_before_a_responder_claims_it_ends_cancelled_with_executed_no() -> Test {
    let claim_grace = Duration::from_secs(10);
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            claim_grace,
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let occupying = Behaviour::Hang.order_id("occupying");
    let _occupied = accepted(&caller, issue_call(&occupying, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the credit taken", &format!("started {occupying}"), GRACE)
        .await?;
    let waiting = accepted(&caller, issue_call("waiting", LONG_CALL_TIMEOUT)?).await?;

    waiting
        .cancel(CancelReason::try_from("changed my mind".to_owned())?)
        .await?;
    let completion = bounded("the call ending", GRACE, waiting.result()).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Cancelled, Executed::No, "")
    );
    responder.exactly("started waiting", 0).await?;
    Ok(())
}

fn billing_descriptor_set() -> Result<FileDescriptorSet, Box<dyn std::error::Error>> {
    Ok(FileDescriptorSet::decode(
        ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET,
    )?)
}

fn billing_file(
    set: &mut FileDescriptorSet,
) -> Result<&mut prost_types::FileDescriptorProto, Box<dyn std::error::Error>> {
    set.file
        .iter_mut()
        .find(|file| file.package() == BILLING_PACKAGE)
        .ok_or_else(|| "the billing contract has no file of its package".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_that_breaks_the_contract_is_rejected_and_the_pushed_revision_keeps_serving_on_every_node()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let mut breaking = billing_descriptor_set()?;
    billing_file(&mut breaking)?
        .message_type
        .iter_mut()
        .filter(|message| message.name() == "IssueRequest")
        .for_each(|message| message.field.clear());

    let rejected = cluster
        .push(2, BILLING_PACKAGE, &breaking.encode_to_vec())
        .await?;

    assert_eq!(rejected.status, 422, "{}", rejected.body);
    for node in 0..3 {
        let through_node = cluster.client(node).await?;
        let completion = through_node.call(issue_call("o-7", CALL_TIMEOUT)?).await;
        assert_eq!(invoice_of(completion)?, invoice_number("o-7"));
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_that_only_adds_to_the_contract_is_accepted_and_the_new_op_is_known_on_every_node()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut additive = billing_descriptor_set()?;
    let file = billing_file(&mut additive)?;
    let service = file
        .service
        .iter_mut()
        .find(|service| service.name() == "Invoices")
        .ok_or("the billing contract has no Invoices service")?;
    let mut archive = service.method[0].clone();
    archive.name = Some("Archive".to_owned());
    service.method.push(archive);

    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &additive.encode_to_vec())
        .await?;

    assert_eq!(pushed.status, 200, "{}", pushed.body);
    for node in 0..3 {
        let through_node = cluster.client(node).await?;
        let call = ostrel_sdk::Call::of("acme.billing.v1.Invoices/Archive".parse()?, Vec::new());
        let failure = failed(through_node.call(call).await)?;
        assert_eq!(
            (failure.code(), failure.executed()),
            (OutcomeCode::NoResponders, Executed::No),
            "node {node}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_call_is_scripted_by_its_order_id() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    let completion = caller
        .call(move_call(&Behaviour::Answer, "o-8", CALL_TIMEOUT)?)
        .await;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    Ok(())
}
