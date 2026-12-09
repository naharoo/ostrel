//! The `Invocation` a Responder is given names the tenant its call was made in: what `tenancy.tenant` resolves
//! for the caller, and the empty tenant where the node resolves none.

use std::error::Error;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::node_config::Extra;
use ostrel_proto::ostrel::gateway::v1::{Invocation, session_server_frame};

use crate::session::{
    Answer, billing_registration, grant_credits, next_frame, open_with_welcome, register,
};
use crate::support::{LONGEST_CALL, Test, accepted, cluster_with, issue_call, options};

const TENANT: &str = "acme";

fn in_tenant(tenant_expression: Option<&str>) -> ClusterOptions {
    let sections = tenant_expression
        .map(|expression| vec![format!("tenancy:\n  tenant: \"{expression}\"")])
        .unwrap_or_default();
    ClusterOptions {
        extra: Extra {
            sections,
            ..options(1).extra
        },
        ..options(1)
    }
}

async fn invocation_of_a_call(
    cluster: &Cluster,
    invoice: &str,
) -> Result<Invocation, Box<dyn Error>> {
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("raw", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let caller = cluster.client(0).await?;
    let _handle = accepted(&caller, issue_call(invoice, LONGEST_CALL)?).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    Ok(invocation)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invocation_names_the_tenant_the_node_resolved_for_its_caller() -> Test {
    let cluster = cluster_with(in_tenant(Some(&format!("'{TENANT}'")))).await?;

    let invocation = invocation_of_a_call(&cluster, "INV-tenant").await?;

    assert_eq!(invocation.tenant, TENANT);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invocation_of_a_caller_with_no_tenant_names_the_empty_tenant() -> Test {
    let cluster = cluster_with(in_tenant(None)).await?;

    let invocation = invocation_of_a_call(&cluster, "INV-no-tenant").await?;

    assert_eq!(invocation.tenant, "");
    Ok(())
}
