//! Acceptance clause 7 of milestone M4: a user's token forwarded to a Responder is gone from the Backend once
//! the call ends, for an ending that completes and for one that fails. This is also the scenario that carries a
//! token through the edge, the Backend and a Responder in one run.

use ostrel_contract_fixtures::passport_contract::Passports;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::issuer::Issuer;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, OutcomeCode as WireCode, SessionClientFrame, session_server_frame,
};

use crate::admission::header_frame;
use crate::session::{Answer, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, final_of};
use crate::user_support::{
    Users, cluster_of_users, failure_result, header_for, pass_result, passports_registration,
    user_token,
};

/// What `Backend` holds of a call: its token field, and whether the record of the call is still there at all,
/// which says that an empty token is a deleted one and not a call that was never written.
struct Held {
    token: String,
    state: String,
}

async fn held_of(cluster: &Cluster, call_id: &str) -> Result<Held, Box<dyn std::error::Error>> {
    Ok(Held {
        token: cluster.redis.call_field(call_id, "forwarded_token").await?,
        state: cluster.redis.call_field(call_id, "state").await?,
    })
}

/// Makes a call of `Passports::VOUCH` on behalf of a user, whose op forwards the token, and ends it with the
/// result `ending` makes of the attempt it is handed.
///
/// While the call runs, the Responder has the token and the Backend holds it. After the end the Backend holds
/// the record of the call, completed, and not the token.
async fn forwarded_and_ended_by(
    ending: impl FnOnce(&AttemptRef) -> SessionClientFrame,
) -> Result<WireCode, Box<dyn std::error::Error>> {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        ..Users::of(&idp)
    })
    .await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let token = user_token(&idp, "alice")?;
    let caller = cluster.raw_client(0).await?;
    let mut call = caller.invoke();
    call.send(header_frame(header_for(Passports::VOUCH, "v-1", &token)))
        .await?;
    let id = accepted_call_id(&mut call).await?.to_string();
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let while_running = held_of(&cluster, &id).await?;

    session
        .send(ending(invocation.r#ref.as_ref().ok_or("no attempt")?))
        .await?;
    let done = final_of(&mut call).await?;
    let after = held_of(&cluster, &id).await?;

    assert_eq!(
        invocation.forwarded_token, token,
        "the Responder is handed the token of the user"
    );
    assert_eq!(
        while_running.token, token,
        "the Backend holds the token while the call runs"
    );
    assert_eq!(after.state, "COMPLETED", "the record of the call is kept");
    assert_eq!(after.token, "", "the token is gone from the Backend");
    Ok(done.outcome.ok_or("no outcome")?.code())
}

/// The mutation that fails both: the step that ends a call leaves the token field in its record.
#[tokio::test(flavor = "multi_thread")]
async fn a_forwarded_token_is_gone_from_the_backend_once_the_call_completes() -> Test {
    let code = Box::pin(forwarded_and_ended_by(|attempt| {
        pass_result(attempt, "v-1")
    }))
    .await?;

    assert_eq!(code, WireCode::Ok);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forwarded_token_is_gone_from_the_backend_once_the_call_fails() -> Test {
    let code = Box::pin(forwarded_and_ended_by(failure_result)).await?;

    assert_ne!(code, WireCode::Ok, "the call ended in failure");
    Ok(())
}
