//! Acceptance clause 5 of milestone M4: an op not exposed on a listener is `NOT_FOUND` there, and served on
//! another listener of the same node.

use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_e2e::raw_client::{RawClient, call_header};
use ostrel_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode, RejectReason as WireReason,
    session_server_frame,
};
use ostrel_testkit::passport_contract::Passports;

use crate::admission::{header_frame, refused};
use crate::session::{Answer, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, final_of};
use crate::user_support::{Users, cluster_of_users, pass_result, passports_registration, visit};

const PARTNERS: &str =
    "  - name: partners\n    kind: grpc\n    bind: 127.0.0.1:0\n    expose: [partners]";

/// The mutation that fails it: a listener serves the ops of every label, not those of its `expose`; the call
/// through `partners` is then served, and `refused` reports an answer that is not a refusal.
#[tokio::test(flavor = "multi_thread")]
async fn an_op_not_exposed_on_a_listener_is_not_found_there_and_served_on_another_listener_of_the_same_node()
-> Test {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        extra: Extra {
            more_listeners: vec![PARTNERS.to_owned()],
            ..Extra::default()
        },
        ..Users::of(&idp)
    })
    .await?;
    let node = cluster.node(0);
    let internal = node.data_endpoint();
    let partners = node
        .listener_endpoint("partners", "http")
        .ok_or("the node did not say which port it took for `partners`")?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;

    let on_partners = refused(
        &cluster,
        &RawClient::connect(&partners, CLIENT_ID, CLIENT_SECRET).await?,
        call_header(Passports::GREET, visit("v-1")),
    )
    .await?;
    let mut served = RawClient::connect(&internal, CLIENT_ID, CLIENT_SECRET)
        .await?
        .invoke();
    served
        .send(header_frame(call_header(Passports::GREET, visit("v-2"))))
        .await?;
    accepted_call_id(&mut served).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    session
        .send(pass_result(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "v-2",
        ))
        .await?;
    let done = final_of(&mut served).await?;

    assert_eq!(
        (
            on_partners.code(),
            on_partners.executed(),
            on_partners.reject_reason()
        ),
        (WireCode::Rejected, WireExecuted::No, WireReason::NotFound)
    );
    assert_eq!(done.outcome.ok_or("no outcome")?.code(), WireCode::Ok);
    Ok(())
}
