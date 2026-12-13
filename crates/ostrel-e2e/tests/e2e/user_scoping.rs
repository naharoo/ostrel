//! Acceptance clause 3 of milestone M4: two users of one client are counted apart by a quota keyed by
//! `user.subject`, and deduplicated apart under the default scope.

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::issuer::Issuer;
use ostrel_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, Invocation, OutcomeCode as WireCode, session_server_frame,
};
use ostrel_testkit::passport_contract::Passports;

use crate::admission::{header_frame, refused};
use crate::session::{Answer, Session, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, final_of};
use crate::user_support::{
    Users, cluster_of_users, header_for, pass_result, passports_registration, user_token,
};

/// A cluster that requires the client token of every call, and a Responder session of that cluster with
/// `credits` invocations granted.
async fn cluster_and_responder(
    idp: &Issuer,
    credits: u32,
) -> Result<(Cluster, Session), Box<dyn std::error::Error>> {
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        ..Users::of(idp)
    })
    .await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) = register(
        &mut session,
        passports_registration("pass", "pass", credits),
    )
    .await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, credits).await?;
    Ok((cluster, session))
}

async fn invocation(session: &mut Session) -> Result<Invocation, Box<dyn std::error::Error>> {
    match next_frame(session).await? {
        session_server_frame::Frame::Invocation(invocation) => Ok(invocation),
        other => Err(format!("the session was given {other:?}, not an invocation").into()),
    }
}

/// Clause 3, the quota: the same client, two user tokens; the second user's call is admitted while the first
/// user is at its limit of one call in flight.
///
/// The mutation that fails it: the user attributes are left out of the environment of a quota key, so
/// `user.subject` reads as nothing and the key is empty. The first user's second call then applies no quota
/// and is admitted, which `refused` reports as an answer other than a refusal.
#[tokio::test(flavor = "multi_thread")]
async fn two_users_of_one_client_are_counted_apart_by_a_quota_keyed_by_user_subject() -> Test {
    let idp = Issuer::start().await?;
    let (cluster, mut session) = cluster_and_responder(&idp, 3).await?;
    let caller = cluster.raw_client(0).await?;
    let (alice, bob) = (user_token(&idp, "alice")?, user_token(&idp, "bob")?);
    let mut first = caller.invoke();
    first
        .send(header_frame(header_for(Passports::RESERVE, "a-1", &alice)))
        .await?;
    accepted_call_id(&mut first).await?;
    let held = invocation(&mut session).await?;

    let again = refused(
        &cluster,
        &caller,
        header_for(Passports::RESERVE, "a-2", &alice),
    )
    .await?;
    let mut other = caller.invoke();
    other
        .send(header_frame(header_for(Passports::RESERVE, "b-1", &bob)))
        .await?;
    accepted_call_id(&mut other).await?;
    let admitted = invocation(&mut session).await?;

    assert_eq!(
        (again.code(), again.executed()),
        (WireCode::Throttled, WireExecuted::No),
        "the first user is at its limit: {again:?}"
    );
    assert_eq!(held.user.map(|user| user.id).as_deref(), Some("alice"));
    assert_eq!(admitted.user.map(|user| user.id).as_deref(), Some("bob"));
    assert_eq!(
        admitted.client.map(|client| client.id),
        held.client.map(|client| client.id),
        "both users call as the same client"
    );
    for (mut call, attempt) in [(first, held.r#ref), (other, admitted.r#ref)] {
        session
            .send(pass_result(attempt.as_ref().ok_or("no attempt")?, "done"))
            .await?;
        let done = final_of(&mut call).await?;
        assert_eq!(done.outcome.ok_or("no outcome")?.code(), WireCode::Ok);
    }
    Ok(())
}

/// Clause 3, the dedup: two calls with one idempotency key but different users do not share a dedup record,
/// and the first user's repeat of the key does, which shows that dedup is in force at all.
///
/// The mutation that fails it: the default dedup scope leaves the user out, so the second user's call joins
/// the first user's, and is `attached` to its call id.
#[tokio::test(flavor = "multi_thread")]
async fn two_calls_with_one_idempotency_key_but_different_users_do_not_share_a_dedup_record() -> Test
{
    let idp = Issuer::start().await?;
    let (cluster, mut session) = cluster_and_responder(&idp, 3).await?;
    let caller = cluster.raw_client(0).await?;
    let (alice, bob) = (user_token(&idp, "alice")?, user_token(&idp, "bob")?);
    let keyed = |token: &str| {
        let mut header = header_for(Passports::STAMP, "v-1", token);
        header.idempotency_key = "k-1".to_owned();
        header_frame(header)
    };
    let mut alices = caller.invoke();
    alices.send(keyed(&alice)).await?;
    let alices_id = accepted_call_id(&mut alices).await?;
    let alices_invocation = invocation(&mut session).await?;
    let mut bobs = caller.invoke();
    bobs.send(keyed(&bob)).await?;
    let bobs_id = accepted_call_id(&mut bobs).await?;
    let bobs_invocation = invocation(&mut session).await?;
    let mut repeat = caller.invoke();
    repeat.send(keyed(&alice)).await?;
    let repeated_id = accepted_call_id(&mut repeat).await?;

    assert_ne!(alices_id, bobs_id, "one call for each user");
    assert_eq!(
        repeated_id, alices_id,
        "the same user and key is one call: dedup is in force"
    );
    assert_ne!(
        alices_invocation.r#ref, bobs_invocation.r#ref,
        "each user's call was served"
    );
    assert_eq!(
        alices_invocation.user.map(|user| user.id).as_deref(),
        Some("alice")
    );
    assert_eq!(
        bobs_invocation.user.map(|user| user.id).as_deref(),
        Some("bob")
    );
    for (mut call, attempt) in [
        (alices, alices_invocation.r#ref),
        (bobs, bobs_invocation.r#ref),
    ] {
        session
            .send(pass_result(attempt.as_ref().ok_or("no attempt")?, "done"))
            .await?;
        final_of(&mut call).await?;
    }
    Ok(())
}
