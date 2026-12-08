//! Who may cancel a call by its idempotency key when several clients share a dedup scope.

use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::RawError;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, CancelRequest, Executed as WireExecuted, KeySelector,
    OutcomeCode as WireCode, cancel_request,
};
use ostrel_testkit::example_contract::Orders;
use tonic::Code;

use crate::support::{
    Test, accepted_frame, cluster_with, create_header_frame, final_of, options, recorded, triple,
};

const OTHER_CLIENT: &str = "e2e-other";
const OPERATOR_CLIENT: &str = "e2e-operator";

fn cancel_by_key_of(op: &str, key: &str, reason: &str) -> CancelRequest {
    CancelRequest {
        selector: Some(cancel_request::Selector::Key(KeySelector {
            op: op.to_owned(),
            idempotency_key: key.to_owned(),
        })),
        reason: reason.to_owned(),
        on_behalf_of: String::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_party_of_the_calls_scope_that_the_cancel_rule_does_not_name_cannot_cancel_it_by_key_and_an_operator_it_names_can()
-> Test {
    let cluster = cluster_with(ostrel_e2e::cluster::ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                    ClientSpec::with_secret(OPERATOR_CLIENT, "operator-secret")?,
                ],
                authz: Authz {
                    cancel: Some(format!(
                        "(caller.client.id != \"\" && caller.client.id == call.client_id) || caller.client.id == \"{OPERATOR_CLIENT}\""
                    )),
                    ..Authz::default()
                },
                idempotency_scope: Some("\"shared\"".to_owned()),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let owner = cluster.raw_client(0).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("keyed-foreign");
    let mut running = owner.invoke();
    running.send(create_header_frame(&order)).await?;
    let accepted = accepted_frame(&mut running).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let stranger = cluster.raw_client_as(2, OTHER_CLIENT).await?;

    let refused = stranger
        .cancel(cancel_by_key_of(Orders::CREATE, &order, "not mine"))
        .await;

    let Err(RawError::Status(refused)) = refused else {
        return Err(format!("a client the rule refuses was answered {refused:?}").into());
    };
    assert_eq!(
        (refused.code(), refused.message()),
        (Code::NotFound, "unknown call")
    );
    let status = recorded(&cluster, 2, accepted.call_id.parse()?).await?;
    assert_eq!(status.state(), WireState::Running);
    assert!(!status.cancel_requested);

    let operator = cluster.raw_client_as(2, OPERATOR_CLIENT).await?;
    let stopped = operator
        .cancel(cancel_by_key_of(Orders::CREATE, &order, "operator"))
        .await;
    let Ok(answer) = stopped else {
        return Err(format!("the operator's cancel by key answered {stopped:?}").into());
    };
    let answered = answer
        .status
        .ok_or("the operator's cancel by key answered no status")?;
    assert_eq!(
        (answered.call_id, answered.cancel_requested),
        (accepted.call_id.clone(), true),
        "the operator the cancel rule names is answered with the status of the call it stopped"
    );
    responder.release("held").await?;
    let ended = final_of(&mut running).await?;
    assert_eq!(
        triple(
            ended
                .outcome
                .as_ref()
                .ok_or("the final frame has no outcome")?
        ),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    Ok(())
}
