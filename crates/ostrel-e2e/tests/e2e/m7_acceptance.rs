//! Acceptance of payload encryption at rest, unary: with the static key provider on Redis a call whose op
//! encrypts completes with everything delivered to the Responder and the caller intact, and the whole keyspace of
//! Redis, read key by key, holds none of the call's protected fields in the clear: not its request, forward blob,
//! forwarded token and user attributes while the call is held before dispatch, and not its result, declared error
//! or cached dedup answer once it is done. With the provider `none` the same calls are stored as they always were.

use std::path::PathBuf;

use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_proto::ostrel::gateway::v1::{
    AppError, CallHeader, InvokeClientFrame, InvokeServerFrame, OutcomeCode, TraceContext,
    session_server_frame,
};
use ostrel_proto::ostrel::internal::v1::ForwardBlob;
use ostrel_testkit::forms_contract::{Bookings, pb};
use ostrel_testkit::passport_contract::Passports;
use prost::Message as _;

use crate::admission::header_frame;
use crate::http_support::{HoldingResponder, SERVED_OPS, Web, booking, cluster_of_forms_on};
use crate::session::{Answer, grant_credits, next_frame, open, register};
use crate::support::{Test, accepted_frame, final_of, options};
use crate::user_support::{
    Users, cluster_of_users, header_for, pass_result, passports_registration, user_token, visit,
};

/// `{ "keys": [ one active key of thirty-two 0x07 bytes ] }`.
const KEYS: &str = r#"{"keys":[{"id":"pk-1","status":"active","key":"BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="}]}"#;

const SAMPLED_TRACE: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

type Invoke = RawStream<InvokeClientFrame, InvokeServerFrame>;

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The key file of the test `name`, which no other test of any process writes.
fn key_file(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path =
        std::env::temp_dir().join(format!("ostrel-m7-keys-{name}-{}.json", std::process::id()));
    std::fs::write(&path, KEYS)?;
    Ok(path)
}

fn encrypting_extra(keys: &std::path::Path, showing_the_subject: bool) -> Extra {
    let mut sections = vec![
        format!(
            "crypto:\n  payload_encryption:\n    provider: static\n    static:\n      keys_file: {}\n",
            keys.display()
        ),
        "defaults:\n  op_policy:\n    encrypt_payloads: true\n".to_owned(),
    ];
    if showing_the_subject {
        sections.push("observability:\n  trace_user_attributes: [subject]\n".to_owned());
    }
    Extra {
        sections,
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

fn traced_header(request_marker: &str, token: &str) -> CallHeader {
    CallHeader {
        trace: Some(TraceContext {
            traceparent: SAMPLED_TRACE.to_owned(),
            ..TraceContext::default()
        }),
        ..header_for(Passports::VOUCH, request_marker, token)
    }
}

/// What a call held before dispatch, and then answered, leaves in Redis.
struct Passport {
    id: String,
    request: Vec<u8>,
    forward: Vec<u8>,
    token: String,
    subject_attribute: Vec<u8>,
    result_marker: &'static str,
    held: Vec<u8>,
    done: ostrel_proto::ostrel::gateway::v1::Final,
    finished: Vec<u8>,
    delivered_token: String,
    delivered_request: Vec<u8>,
    identities_delivered: bool,
}

/// A Passports call whose op's cluster encrypts or not, as `extra` says, held before dispatch (the Responder
/// holds no credit), read, then delivered and answered with `result_marker`.
async fn passport_call(
    extra: Extra,
    subject: &str,
) -> Result<Passport, Box<dyn std::error::Error>> {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_users(Users {
        require_client_auth: true,
        extra,
        ..Users::of(&idp)
    })
    .await?;
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    let token = user_token(&idp, subject)?;
    let caller = cluster.raw_client(0).await?;
    let mut call = caller.invoke();
    call.send(header_frame(traced_header("request-marker-visit", &token)))
        .await?;
    let id = crate::support::accepted_call_id(&mut call)
        .await?
        .to_string();

    let held = cluster.redis.keyspace_dump().await?;
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let request = invocation.payload.clone().ok_or("no request payload")?;
    let forward = ForwardBlob {
        client: invocation.client.clone(),
        user: invocation.user.clone(),
    }
    .encode_to_vec();
    let result_marker = "result-marker-visit";
    session
        .send(pass_result(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            result_marker,
        ))
        .await?;
    let done = final_of(&mut call).await?;
    let finished = cluster.redis.keyspace_dump().await?;
    Ok(Passport {
        id,
        request,
        forward,
        subject_attribute: plain_subject_attribute(subject)?,
        token,
        result_marker,
        held,
        done,
        finished,
        delivered_token: invocation.forwarded_token.clone(),
        delivered_request: invocation.payload.clone().ok_or("no request payload")?,
        identities_delivered: invocation.client.is_some() && invocation.user.is_some(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unary_call_is_delivered_intact_while_the_keyspace_holds_none_of_its_protected_fields_in_the_clear()
-> Test {
    let keys = key_file("unary-keyspace")?;
    let subject = "alice-the-marker";
    let passport = passport_call(encrypting_extra(&keys, true), subject).await?;
    std::fs::remove_file(&keys)?;

    assert!(
        contains(&passport.held, passport.id.as_bytes()),
        "the scan reads the record of the call"
    );
    assert_eq!(
        passport.delivered_request,
        visit("request-marker-visit"),
        "the Responder is handed the request intact"
    );
    assert_eq!(
        passport.delivered_token, passport.token,
        "the Responder is handed the token intact"
    );
    assert!(
        passport.identities_delivered,
        "the Responder is handed the identities intact"
    );
    for (what, bytes) in [
        ("the request", passport.request.as_slice()),
        ("the forward blob", passport.forward.as_slice()),
        ("the forwarded token", passport.token.as_bytes()),
        ("the user attributes", passport.subject_attribute.as_slice()),
        ("the request marker", b"request-marker-visit"),
    ] {
        assert!(
            !contains(&passport.held, bytes),
            "{what} is in the clear while the call is held before dispatch"
        );
        assert!(
            !contains(&passport.finished, bytes),
            "{what} is in the clear once the call is done"
        );
    }
    assert!(
        !contains(&passport.finished, passport.result_marker.as_bytes()),
        "the result is in the clear once the call is done"
    );
    assert_eq!(
        passport.done.outcome.ok_or("no outcome")?.code(),
        OutcomeCode::Ok
    );
    assert_eq!(
        passport.done.payload,
        crate::user_support::pass(passport.result_marker),
        "the caller is handed the result intact"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_key_provider_a_call_is_stored_as_it_always_was() -> Test {
    let subject = "alice-the-marker";
    let passport = passport_call(Extra::default(), subject).await?;

    assert!(contains(&passport.held, passport.id.as_bytes()));
    assert!(
        contains(&passport.held, &passport.request),
        "the request is stored as sent"
    );
    assert!(
        contains(&passport.held, passport.token.as_bytes()),
        "the forwarded token is stored as sent"
    );
    assert!(
        contains(&passport.finished, passport.result_marker.as_bytes()),
        "the result is stored as the Responder answered"
    );
    assert_eq!(
        passport.done.outcome.ok_or("no outcome")?.code(),
        OutcomeCode::Ok
    );
    Ok(())
}

fn booking_header(request_marker: &str, key: &str) -> CallHeader {
    CallHeader {
        idempotency_key: key.to_owned(),
        ..call_header(Bookings::BOOK, booking(request_marker).encode_to_vec())
    }
}

/// The call the caller opens, with whether the node attached it to the call of an earlier request under the key.
async fn opened(
    raw: &RawClient,
    header: CallHeader,
) -> Result<(Invoke, String, bool), Box<dyn std::error::Error>> {
    let mut stream = raw.invoke();
    stream.send(header_frame(header)).await?;
    let accepted = accepted_frame(&mut stream).await?;
    Ok((stream, accepted.call_id, accepted.attached))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_a_declared_error_and_the_answers_a_duplicate_is_served_are_never_in_the_keyspace_in_the_clear()
-> Test {
    let keys = key_file("results-keyspace")?;
    let cluster = cluster_of_forms_on(
        &Web::of_clients(),
        ostrel_e2e::cluster::ClusterOptions {
            extra: encrypting_extra(&keys, false),
            ..options(1)
        },
    )
    .await?;
    std::fs::remove_file(&keys)?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 4).await?;
    let raw = cluster.raw_client(0).await?;
    let confirmation = pb::Confirmation {
        booking_id: "result-marker-booking".to_owned(),
        note: "result-marker-note".to_owned(),
    }
    .encode_to_vec();
    let refusal = AppError {
        r#type: "acme.forms.v1.Refused".to_owned(),
        payload: pb::Refused {
            reason: "error-marker-reason".to_owned(),
        }
        .encode_to_vec(),
        retryable: false,
        message: "plain-message".to_owned(),
    };

    let (mut first, first_id, first_attached) =
        opened(&raw, booking_header("request-marker-1", "k-1")).await?;
    let invocation = responder.invocation().await?;
    responder
        .confirm(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "result-marker-booking",
            "result-marker-note",
        )
        .await?;
    let first_done = final_of(&mut first).await?;
    let (mut first_again, again_id, first_again_attached) =
        opened(&raw, booking_header("request-marker-1", "k-1")).await?;
    let first_again_done = final_of(&mut first_again).await?;

    let mut second = raw.invoke();
    second
        .send(header_frame(call_header(
            Bookings::HOLD,
            booking("request-marker-2").encode_to_vec(),
        )))
        .await?;
    accepted_frame(&mut second).await?;
    let invocation = responder.invocation().await?;
    responder
        .refuse_saying(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "error-marker-reason",
            "plain-message",
        )
        .await?;
    let second_done = final_of(&mut second).await?;
    let kept = cluster.redis.keyspace_dump().await?;

    assert!(!first_attached && first_again_attached);
    assert_eq!(
        again_id, first_id,
        "the duplicate is the call of the original"
    );
    for done in [&first_done, &first_again_done] {
        assert_eq!(
            done.outcome.as_ref().ok_or("no outcome")?.code(),
            OutcomeCode::Ok
        );
        assert_eq!(done.payload, confirmation, "the result is delivered intact");
    }
    let outcome = second_done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(outcome.code(), OutcomeCode::AppError);
    assert_eq!(
        outcome.app_error.as_ref(),
        Some(&refusal),
        "the declared error is delivered intact"
    );
    assert!(
        contains(&kept, first_id.as_bytes()),
        "the scan reads the record of the call"
    );
    assert!(
        contains(&kept, b"plain-message"),
        "the message of a declared error stays readable, as the spec says"
    );
    for marker in [
        "request-marker-1",
        "request-marker-2",
        "result-marker-booking",
        "result-marker-note",
        "error-marker-reason",
    ] {
        assert!(
            !contains(&kept, marker.as_bytes()),
            "{marker} is in the keyspace in the clear"
        );
    }
    Ok(())
}
