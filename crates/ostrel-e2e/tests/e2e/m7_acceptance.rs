//! Acceptance of payload encryption at rest, unary: with the static key provider on Redis a call whose op
//! encrypts completes with everything delivered to the Responder intact, and while the call runs what Redis holds
//! of its request, forward blob, forwarded token and user attributes is not their plaintext.

use std::path::PathBuf;

use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::Extra;
use ostrel_proto::ostrel::gateway::v1::{CallHeader, TraceContext, session_server_frame};
use ostrel_proto::ostrel::internal::v1::ForwardBlob;
use ostrel_testkit::passport_contract::Passports;
use prost::Message as _;

use crate::admission::header_frame;
use crate::session::{Answer, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_call_id, final_of};
use crate::user_support::{
    Users, cluster_of_users, header_for, pass_result, passports_registration, user_token,
};

/// `{ "keys": [ one active key of thirty-two 0x07 bytes ] }`.
const KEYS: &str = r#"{"keys":[{"id":"pk-1","status":"active","key":"BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="}]}"#;

const SAMPLED_TRACE: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn key_file() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path =
        std::env::temp_dir().join(format!("ostrel-m7-keys-unary-{}.json", std::process::id()));
    std::fs::write(&path, KEYS)?;
    Ok(path)
}

fn encrypting_extra(keys: &std::path::Path) -> Extra {
    Extra {
        sections: vec![
            format!(
                "crypto:\n  payload_encryption:\n    provider: static\n    static:\n      keys_file: {}\n",
                keys.display()
            ),
            "defaults:\n  op_policy:\n    encrypt_payloads: true\n".to_owned(),
            "observability:\n  trace_user_attributes: [subject]\n".to_owned(),
        ],
        ..Extra::default()
    }
}

/// The encoding of the one user attribute the spans show, as a plaintext record would keep it.
fn plain_subject_attribute(subject: &str) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let mut encoded = b"subject".to_vec();
    encoded.push(0x12);
    encoded.push(u8::try_from(subject.len())?);
    encoded.extend_from_slice(subject.as_bytes());
    Ok(encoded)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unary_call_is_delivered_intact_while_redis_holds_none_of_its_protected_fields_in_the_clear()
-> Test {
    let idp = Issuer::start().await?;
    let keys = key_file()?;
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        extra: encrypting_extra(&keys),
        ..Users::of(&idp)
    })
    .await?;
    std::fs::remove_file(&keys)?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let subject = "alice-the-marker";
    let token = user_token(&idp, subject)?;
    let caller = cluster.raw_client(0).await?;
    let mut call = caller.invoke();
    let header = CallHeader {
        trace: Some(TraceContext {
            traceparent: SAMPLED_TRACE.to_owned(),
            ..TraceContext::default()
        }),
        ..header_for(Passports::VOUCH, "visit-the-request-marker", &token)
    };
    call.send(header_frame(header)).await?;
    let id = accepted_call_id(&mut call).await?.to_string();
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };

    let held = cluster.redis.call_dump(&id).await?;
    let request = invocation.payload.clone().ok_or("no request payload")?;
    let forward = ForwardBlob {
        client: invocation.client.clone(),
        user: invocation.user.clone(),
    }
    .encode_to_vec();
    session
        .send(pass_result(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "visit-the-request-marker",
        ))
        .await?;
    let done = final_of(&mut call).await?;

    assert!(
        contains(&held, id.as_bytes()),
        "the scan reads the record of the call"
    );
    assert_eq!(
        request,
        crate::user_support::visit("visit-the-request-marker"),
        "the Responder is handed the request intact"
    );
    assert_eq!(
        invocation.forwarded_token, token,
        "the Responder is handed the token intact"
    );
    assert!(
        invocation.client.is_some() && invocation.user.is_some(),
        "the Responder is handed the identities intact"
    );
    assert!(
        !contains(&held, &request),
        "the request is not in the clear"
    );
    assert!(
        !contains(&held, &forward),
        "the forward blob is not in the clear"
    );
    assert!(
        !contains(&held, token.as_bytes()),
        "the forwarded token is not in the clear"
    );
    assert!(
        !contains(&held, &plain_subject_attribute(subject)?),
        "the user attributes are not in the clear"
    );
    assert_eq!(
        done.outcome.ok_or("no outcome")?.code(),
        ostrel_proto::ostrel::gateway::v1::OutcomeCode::Ok
    );
    Ok(())
}
