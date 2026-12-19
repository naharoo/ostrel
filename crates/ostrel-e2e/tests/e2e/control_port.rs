//! The control port: who may push which contract, what a push that changes nothing does, a removal a
//! registration blocks, and the revision a running call keeps.

use ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET;
use ostrel_contract_fixtures::example_contract;
use ostrel_e2e::cluster::{Cluster, ClusterOptions, ControlAnswer};
use ostrel_e2e::config_options::{ConfigOptions, ControlPrincipal, ControlRole};
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::wait::{GRACE, read_within, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Deregister, invoke_server_frame, session_client_frame,
};
use serde_json::{Value, json};

use crate::session::{Answer, billing_registration, frame, open, register};
use crate::support::{BILLING_PACKAGE, Test, cluster_with, issue_header_frame, options};

const OWNER: &str = "e2e-owner";
const OPERATOR: &str = "e2e-operator";
const VIEWER: &str = "e2e-viewer";

fn owned_by_one_principal() -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                control_principals: vec![
                    ControlPrincipal::new(VIEWER, ControlRole::Viewer),
                    ControlPrincipal::new(OPERATOR, ControlRole::Operator),
                    ControlPrincipal::new(OWNER, ControlRole::Operator),
                ],
                ..ConfigOptions::default()
            },
            sections: vec![format!(
                "registry:\n  ownership:\n    - prefix: acme.billing.\n      allow: \"control.subject == '{OWNER}'\""
            )],
            ..Extra::default()
        },
        ..options(2)
    }
}

/// The status, the title of the problem and the codes and paths of its errors.
fn problem(answer: &ControlAnswer) -> (u16, Value, Value) {
    let codes: Vec<Value> = answer
        .body
        .get("errors")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |errors| {
            errors
                .iter()
                .map(|error| json!([error.get("code"), error.get("path")]))
                .collect()
        });
    (
        answer.status,
        answer.body.get("title").cloned().unwrap_or(Value::Null),
        Value::Array(codes),
    )
}

async fn push_as(
    cluster: &Cluster,
    subject: &str,
    contract: &Contract,
    force: bool,
) -> Result<ControlAnswer, Box<dyn std::error::Error>> {
    let token = cluster.issuer.token(subject)?;
    Ok(cluster
        .push_with(
            0,
            Some(&token),
            BILLING_PACKAGE,
            &contract.descriptor_set,
            force,
        )
        .await?)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_is_allowed_to_the_principal_that_owns_the_package_and_to_no_other_whatever_its_role()
-> Test {
    let cluster = cluster_with(owned_by_one_principal()).await?;
    let additive = Contract::of(DESCRIPTOR_SET)?.with_rpc("Invoices", "Archive")?;
    let owner_token = cluster.issuer.token(OWNER)?;

    let owner_pushes = push_as(&cluster, OWNER, &additive, false).await?;
    let operator_pushes = push_as(&cluster, OPERATOR, &additive, false).await?;
    let viewer_pushes = push_as(&cluster, VIEWER, &additive, false).await?;
    let viewer_checks = cluster
        .check_as(
            0,
            &cluster.issuer.token(VIEWER)?,
            BILLING_PACKAGE,
            &additive.descriptor_set,
        )
        .await?;
    let owner_checks = cluster
        .check_as(0, &owner_token, BILLING_PACKAGE, &additive.descriptor_set)
        .await?;
    let owner_pushes_unowned = cluster
        .push_with(
            0,
            Some(&owner_token),
            example_contract::PACKAGE,
            example_contract::DESCRIPTOR_SET,
            false,
        )
        .await?;

    assert_eq!(owner_pushes.status, 200, "{:?}", owner_pushes.body);
    assert_eq!(owner_pushes.body.get("revision"), Some(&json!(2)));
    let not_the_owner = (
        403,
        json!("Forbidden"),
        json!([["NOT_OWNER", BILLING_PACKAGE]]),
    );
    assert_eq!(problem(&operator_pushes), not_the_owner);
    assert_eq!(problem(&viewer_pushes), not_the_owner);
    assert_eq!(problem(&viewer_checks), not_the_owner);
    assert_eq!(owner_checks.status, 200, "{:?}", owner_checks.body);
    assert_eq!(
        problem(&owner_pushes_unowned),
        (
            403,
            json!("Forbidden"),
            json!([["ADMIN_ONLY", example_contract::PACKAGE]])
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_breaking_push_is_rejected_a_forced_one_needs_an_admin_and_a_request_without_a_valid_token_or_package_is_refused()
-> Test {
    let cluster = cluster_with(owned_by_one_principal()).await?;
    let original = Contract::of(DESCRIPTOR_SET)?;
    let additive = original.clone().with_rpc("Invoices", "Archive")?;
    let breaking = original.with_request_type("Invoices", "Issue", ".acme.billing.v1.Invoice")?;
    let owner_token = cluster.issuer.token(OWNER)?;

    let owner_breaks = push_as(&cluster, OWNER, &breaking, false).await?;
    let owner_forces = push_as(&cluster, OWNER, &breaking, true).await?;
    let admin_forces = cluster
        .push_with(
            0,
            Some(&cluster.admin_token()?),
            BILLING_PACKAGE,
            &breaking.descriptor_set,
            true,
        )
        .await?;
    let without_token = cluster
        .push_with(0, None, BILLING_PACKAGE, &additive.descriptor_set, false)
        .await?;
    let with_garbage = cluster
        .push_with(
            0,
            Some("garbage"),
            BILLING_PACKAGE,
            &additive.descriptor_set,
            false,
        )
        .await?;
    let not_in_the_set = cluster
        .push_with(
            0,
            Some(&owner_token),
            "acme.nothing.v1",
            &additive.descriptor_set,
            false,
        )
        .await?;

    assert_eq!(
        problem(&owner_breaks),
        (
            422,
            json!("Contract rejected"),
            json!([["RPC_TYPES_CHANGED", "acme.billing.v1.Invoices/Issue"]])
        )
    );
    assert_eq!(
        problem(&owner_forces),
        (
            403,
            json!("Forbidden"),
            json!([["FORCE_REQUIRES_ADMIN", BILLING_PACKAGE]])
        )
    );
    assert_eq!(admin_forces.status, 200, "{:?}", admin_forces.body);
    assert_eq!(admin_forces.body.get("revision"), Some(&json!(2)));
    assert_eq!(
        problem(&without_token),
        (401, json!("Unauthorized"), json!([]))
    );
    assert_eq!(
        problem(&with_garbage),
        (401, json!("Unauthorized"), json!([]))
    );
    assert_eq!(
        problem(&not_in_the_set),
        (
            422,
            json!("Contract rejected"),
            json!([["PACKAGE_NOT_IN_SET", "acme.nothing.v1"]])
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_of_the_bytes_the_cluster_holds_returns_its_revision_and_writes_no_new_one() -> Test
{
    let cluster = cluster_with(options(2)).await?;
    let additive = Contract::of(DESCRIPTOR_SET)?.with_rpc("Invoices", "Archive")?;

    let again = cluster.push(1, BILLING_PACKAGE, DESCRIPTOR_SET).await?;
    let next = cluster
        .push(0, BILLING_PACKAGE, &additive.descriptor_set)
        .await?;

    assert_eq!(
        (again.status, again.body.get("revision")),
        (200, Some(&json!(1)))
    );
    assert_eq!(
        again.body.get("content_hash"),
        Some(&json!(Contract::of(DESCRIPTOR_SET)?.content_hash))
    );
    assert_eq!(
        (next.status, next.body.get("revision")),
        (200, Some(&json!(2)))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revision_that_removes_an_rpc_a_responder_serves_is_rejected_until_the_responder_deregisters()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let original = Contract::of(DESCRIPTOR_SET)?;
    let additive = original.clone().with_rpc("Invoices", "Archive")?;
    let archive = "acme.billing.v1.Invoices/Archive";
    cluster
        .push_everywhere(0, BILLING_PACKAGE, &additive.descriptor_set)
        .await?;
    let mut session = open(&cluster.raw_client(1).await?).await?;
    let Answer::Registered(registered) = register(
        &mut session,
        ostrel_gateway_proto::ostrel::gateway::v1::Register {
            ops: vec![archive.to_owned()],
            descriptor_set: additive.descriptor_set.clone(),
            descriptor_hash: additive.content_hash.clone(),
            ..billing_registration("archive", "raw")
        },
    )
    .await?
    else {
        return Err("the registration was refused".into());
    };

    let blocked = cluster
        .push(0, BILLING_PACKAGE, &original.descriptor_set)
        .await?;
    session
        .send(frame(session_client_frame::Frame::Deregister(Deregister {
            reg_id: registered.reg_id,
        })))
        .await?;
    let allowed = until("the removal allowed", GRACE, || async {
        let answer = cluster
            .push(0, BILLING_PACKAGE, &original.descriptor_set)
            .await
            .ok()?;
        (answer.status == 200).then_some(answer)
    })
    .await?;

    assert_eq!(
        problem(&blocked),
        (
            422,
            json!("Contract rejected"),
            json!([["RPC_DELETED", archive]])
        )
    );
    assert_eq!(
        (allowed.status, allowed.body.get("revision")),
        (200, Some(&json!(3))),
        "{:?}",
        allowed.body
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_keeps_the_revision_it_was_admitted_under_while_a_new_one_is_pushed_and_the_next_call_gets_the_new_one()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let raw = cluster.raw_client(0).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-revision");
    let mut running = raw.invoke();
    running.send(issue_header_frame(&order)).await?;
    let first = accepted_revision(&mut running).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let additive = Contract::of(DESCRIPTOR_SET)?.with_rpc("Invoices", "Archive")?;

    cluster
        .push_everywhere(0, BILLING_PACKAGE, &additive.descriptor_set)
        .await?;
    let mut next = raw.invoke();
    next.send(issue_header_frame("o-after")).await?;
    let second = accepted_revision(&mut next).await?;
    responder.release("held").await?;
    let finished = crate::support::final_of(&mut running).await?;

    assert_eq!((first, second), (1, 2));
    assert_eq!(
        finished
            .outcome
            .as_ref()
            .map(ostrel_gateway_proto::ostrel::gateway::v1::Outcome::code),
        Some(ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode::Ok)
    );
    Ok(())
}

async fn accepted_revision<Out>(
    stream: &mut ostrel_e2e::raw_client::RawStream<
        Out,
        ostrel_gateway_proto::ostrel::gateway::v1::InvokeServerFrame,
    >,
) -> Result<u32, Box<dyn std::error::Error>> {
    read_within::<_, Box<dyn std::error::Error>>("the Accepted frame of a call", GRACE, async {
        loop {
            match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(invoke_server_frame::Frame::Accepted(accepted)) => {
                    return Ok(accepted.revision);
                }
                Some(invoke_server_frame::Frame::Keepalive(_)) => {}
                other => {
                    return Err(format!("the stream answered {other:?} before Accepted").into());
                }
            }
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn every_node_that_started_appends_node_started_and_the_control_port_appends_what_it_does_and_refuses()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let started = until(
        "node.started of both nodes and the pushes of the setup",
        GRACE,
        || async {
            let actions = cluster.redis.audit_actions().await.ok()?;
            (actions.len() == 4).then_some(actions)
        },
    )
    .await?;

    let pushed = cluster.push(0, BILLING_PACKAGE, DESCRIPTOR_SET).await?;
    let refused = cluster
        .push_with(0, None, BILLING_PACKAGE, DESCRIPTOR_SET, false)
        .await?;
    let refused_again = cluster
        .push_with(0, None, BILLING_PACKAGE, DESCRIPTOR_SET, false)
        .await?;
    let pushed_after = cluster.push(0, BILLING_PACKAGE, DESCRIPTOR_SET).await?;

    assert_eq!(pushed.status, 200);
    assert_eq!(pushed_after.status, 200);
    assert_eq!(refused.status, 401);
    assert_eq!(refused_again.status, 401);
    assert_eq!(
        started
            .iter()
            .filter(|action| *action == "node.started")
            .count(),
        2,
        "each of the two nodes appended node.started: {started:?}"
    );
    assert_eq!(
        started.first().map(String::as_str),
        Some("node.started"),
        "{started:?}"
    );
    let appended = until("the pushes and a refusal appended", GRACE, || async {
        let actions = cluster.redis.audit_actions().await.ok()?;
        (actions.len() >= started.len() + 3).then_some(actions)
    })
    .await?;
    assert_eq!(
        appended.get(started.len()..),
        Some(
            [
                "contract.pushed".to_owned(),
                "control.denied".to_owned(),
                "contract.pushed".to_owned()
            ]
            .as_slice()
        ),
        "the push, one refusal of the two from one peer and the push after them were appended, in that order, after what the start appended: {appended:?}"
    );
    Ok(())
}
