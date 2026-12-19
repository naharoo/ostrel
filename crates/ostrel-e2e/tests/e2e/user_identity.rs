//! Acceptance clauses 1 and 2 of milestone M4: a public listener serves a caller that holds a user token alone,
//! and a user token that cannot be trusted is refused `UNAUTHENTICATED` with nothing written.

use std::error::Error;

use ostrel_contract_fixtures::passport_contract::{Passports, pb};
use ostrel_e2e::issuer::{Issuer, now_seconds};
use ostrel_e2e::raw_client::{RawClient, call_header};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode, RejectReason as WireReason,
    session_server_frame,
};
use prost::Message as _;
use serde_json::{Value, json};

use crate::admission::{header_frame, refused};
use crate::session::{Answer, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, final_of};
use crate::user_support::{
    Users, claims, cluster_of_users, header_for, pass_result, passports_registration, user_token,
    visit, with_claim,
};

/// Clause 1: a public gRPC listener without client auth serves a call made with a user token alone, and
/// refuses one without a token.
///
/// The mutation that fails it: a listener that requires no client auth reads the call as made by nobody (the
/// token of the header is not used), so the Responder is told no user.
#[tokio::test(flavor = "multi_thread")]
async fn a_public_listener_serves_a_call_made_with_a_user_token_alone_and_refuses_one_without_a_token()
-> Test {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_users(Users::of(&idp)).await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let caller = RawClient::without_credentials(&cluster.node(0).data_endpoint())?;

    let mut call = caller.invoke();
    call.send(header_frame(header_for(
        Passports::GREET,
        "v-1",
        &user_token(&idp, "alice")?,
    )))
    .await?;
    accepted_call_id(&mut call).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let acting_user = invocation.user.map(|user| user.id);
    let acting_client = invocation.client.map(|client| client.id);
    session
        .send(pass_result(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "v-1",
        ))
        .await?;
    let done = final_of(&mut call).await?;

    assert_eq!(acting_user.as_deref(), Some("alice"));
    assert_eq!(
        acting_client.as_deref(),
        Some(""),
        "a caller that holds a user token alone has no client identity"
    );
    let outcome = done.outcome.ok_or("the call has no outcome")?;
    assert_eq!(outcome.code(), WireCode::Ok, "{outcome:?}");
    assert_eq!(
        pb::Pass::decode(done.payload.as_slice())?,
        pb::Pass {
            visit_id: "v-1".to_owned()
        }
    );
    let without_a_token = refused(
        &cluster,
        &caller,
        call_header(Passports::GREET, visit("v-2")),
    )
    .await?;
    assert_eq!(
        (
            without_a_token.code(),
            without_a_token.executed(),
            without_a_token.reject_reason()
        ),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::Unauthenticated
        )
    );
    Ok(())
}

/// The claims of a token whose life ended an hour ago.
fn expired(idp: &Issuer) -> Result<Value, Box<dyn Error>> {
    let now = now_seconds()?;
    let live = claims(idp, "alice", Some("acme"))?;
    Ok(with_claim(
        with_claim(live, "iat", json!(now - 7_200)),
        "exp",
        json!(now - 3_600),
    ))
}

/// Sends `token` as the user of a call to a node that trusts `idp`, and asserts the refusal clause 2 names:
/// `REJECTED`, `UNAUTHENTICATED`, `executed: NO`, no call id, and nothing written, which `refused` reads from
/// the Backend's call keys and the nodes' counts before and after.
///
/// A call made with a token that has none of the defect is then admitted, so that the refusal is the defect's
/// and not something that refuses every call of this cluster.
async fn refuses_the_token_and_admits_a_sound_one(
    token: &str,
    required: &[&str],
    idp: &Issuer,
) -> Test {
    let cluster = cluster_of_users(Users {
        required,
        ..Users::of(idp)
    })
    .await?;
    let caller = RawClient::without_credentials(&cluster.node(0).data_endpoint())?;

    let outcome = refused(
        &cluster,
        &caller,
        header_for(Passports::GREET, "v-1", token),
    )
    .await?;

    assert_eq!(
        (
            outcome.code(),
            outcome.executed(),
            outcome.reject_reason(),
            outcome.call_id.as_str()
        ),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::Unauthenticated,
            ""
        ),
        "{outcome:?}"
    );
    let sound = idp.mint(&claims(idp, "alice", Some("acme"))?)?;
    let mut call = caller.invoke();
    call.send(header_frame(header_for(Passports::GREET, "v-2", &sound)))
        .await?;
    accepted_call_id(&mut call).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_token_that_has_expired_is_rejected_unauthenticated_and_nothing_is_written() -> Test
{
    let idp = Issuer::start().await?;
    let token = idp.mint(&expired(&idp)?)?;

    refuses_the_token_and_admits_a_sound_one(&token, &["subject"], &idp).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_token_from_an_issuer_no_node_trusts_is_rejected_unauthenticated_and_nothing_is_written()
-> Test {
    let idp = Issuer::start().await?;
    let elsewhere = with_claim(
        claims(&idp, "alice", Some("acme"))?,
        "iss",
        json!("https://idp.elsewhere.invalid"),
    );
    let token = idp.mint(&elsewhere)?;

    refuses_the_token_and_admits_a_sound_one(&token, &["subject"], &idp).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_token_signed_with_a_key_its_issuer_does_not_publish_is_rejected_unauthenticated_and_nothing_is_written()
-> Test {
    let idp = Issuer::start().await?;
    let forger = Issuer::start().await?;
    let token = forger.mint(&claims(&idp, "alice", Some("acme"))?)?;

    refuses_the_token_and_admits_a_sound_one(&token, &["subject"], &idp).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_token_that_lacks_an_attribute_the_node_requires_is_rejected_unauthenticated_and_nothing_is_written()
-> Test {
    let idp = Issuer::start().await?;
    let token = idp.mint(&claims(&idp, "alice", None)?)?;

    refuses_the_token_and_admits_a_sound_one(&token, &["subject", "tenant"], &idp).await
}
