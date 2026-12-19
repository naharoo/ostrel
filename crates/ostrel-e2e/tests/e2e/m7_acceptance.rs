//! Acceptance of payload encryption at rest, unary: with the static key provider on Redis a call whose op
//! encrypts completes with everything delivered to the Responder and the caller intact, and the whole keyspace of
//! Redis, read key by key, holds none of the call's protected fields in the clear: not its request, forward blob,
//! forwarded token and user attributes while the call is held before dispatch, and not its result, declared error
//! or cached dedup answer once it is done. With the provider `none` the same calls are stored as they always were.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_contract_fixtures::broadcast_contract::{self, Notices};
use ostrel_contract_fixtures::forms_contract::{Bookings, pb};
use ostrel_contract_fixtures::passport_contract::Passports;
use ostrel_core::armed_waits::{
    CALL_WATCH_LABEL, HTTP_POLL_LABEL, STREAM_POLL_LABEL, instance_label,
};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions, client_key_pair};
use ostrel_e2e::config_options::{ControlPrincipal, ControlRole};
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, CallHeader, Executed, InvokeClientFrame, InvokeServerFrame, Item, OutcomeCode,
    Register, Result as WireResult, SessionClientFrame, SessionItem, TraceContext,
    invoke_client_frame, invoke_server_frame::Frame as InvokeFrame, result as wire_result,
    session_client_frame, session_server_frame,
};
use ostrel_proto::ostrel::internal::v1::ForwardBlob;
use ostrel_sdk::{Client, ClientId, Config, Credentials, Endpoint, PrivateKey};
use ostrel_testkit::fake_kms::{FakeKms, KmsOperation};
use prost::Message as _;
use reqwest::Method;
use serde_json::json;

use crate::admission::header_frame;
use crate::http_support::{HoldingResponder, SERVED_OPS, Web, booking, cluster_of_forms_on};
use crate::http_support::{JSON, Request, client_token, http_listener, web_url};
use crate::kms_support;
use crate::sealed_patterns::{self, Field};
use crate::session::{
    Answer, Session, grant_credits, heartbeat_acked, next_frame, open, register, result_frame,
};
use crate::stream_capability::{CHAT, WATCH, streaming_billing};
use crate::stream_invocation::{invocation_of, item, serving, windowed};
use crate::stream_items::Stream;
use crate::support::{
    BILLING_PACKAGE, LONG_CALL, Test, accepted, accepted_call_id, accepted_frame,
    broadcast_final_of, cluster_with, final_of, invoice_of, issue_call, move_call,
    on_a_manual_clock, options, with_tokens_out_of_reach_of_the_clock,
};
use crate::user_support::{
    Users, cluster_of_users, header_for, pass_result, passports_registration, user_token, visit,
};

/// `{ "keys": [ one active key of thirty-two 0x07 bytes ] }`.
const KEYS: &str = r#"{"keys":[{"id":"pk-1","status":"active","key":"BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="}]}"#;

pub(crate) const SAMPLED_TRACE: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

type Invoke = RawStream<InvokeClientFrame, InvokeServerFrame>;

pub(crate) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The key file of the test `name`, which no other test of any process writes.
pub(crate) fn key_file(name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let path =
        std::env::temp_dir().join(format!("ostrel-m7-keys-{name}-{}.json", std::process::id()));
    std::fs::write(&path, KEYS)?;
    Ok(path)
}

pub(crate) fn crypto_section(keys: &std::path::Path) -> String {
    format!(
        "crypto:\n  payload_encryption:\n    provider: static\n    static:\n      keys_file: {}\n",
        keys.display()
    )
}

fn encrypting_extra(keys: &std::path::Path, showing_the_subject: bool) -> Extra {
    let mut sections = vec![
        crypto_section(keys),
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
    done: ostrel_gateway_proto::ostrel::gateway::v1::Final,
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
    let id = accepted_call_id(&mut call).await?.to_string();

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
    let passport = Box::pin(passport_call(encrypting_extra(&keys, true), subject)).await?;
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
    let passport = Box::pin(passport_call(Extra::default(), subject)).await?;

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
        ClusterOptions {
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

pub(crate) fn encrypted_window(options: &mut ostrel_gateway_proto::ostrel::OpOptions) {
    windowed(options);
    options.encrypt_payloads = Some(true);
}

/// A manual-clock cluster of one node that encrypts, serving the billing contract with its streaming ops, whose
/// node drops the notifications of a stream: an item written is then read only by the poll, which waits for the
/// clock, so it stays in Redis as long as the scenario holds the clock.
async fn encrypting_cluster_of_streams(
    keys: &std::path::Path,
    with_http: bool,
) -> Result<(Cluster, ostrel_e2e::descriptors::Contract), Box<dyn std::error::Error>> {
    let mut options = on_a_manual_clock(1);
    options.extra.sections = vec![crypto_section(keys)];
    options.extra.interference = true;
    if with_http {
        options.extra.more_listeners = vec![http_listener(&Web::of_clients())];
    }
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contract = streaming_billing()?
        .with_op_options("Invoices", "Watch", encrypted_window)?
        .with_op_options("Invoices", "Chat", encrypted_window)?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &contract.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok((cluster, contract))
}

/// Waits until the node of launch `launch` has dropped `count` notifications of a stream.
async fn until_dropped(interventions: &Interventions, launch: &str, count: usize) -> Test {
    until(
        "the node dropping the stream notifications",
        GRACE,
        || async {
            let said = interventions.acknowledged(launch).ok()?;
            (said
                .iter()
                .filter(|line| line.as_str() == "dropped StreamActivity")
                .count()
                >= count)
                .then_some(())
        },
    )
    .await?;
    Ok(())
}

const UP_MARKERS: [&str; 2] = ["up-marker-first", "up-marker-second"];
const DOWN_MARKERS: [&str; 2] = ["down-marker-one", "down-marker-two"];

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_over_grpc_delivers_every_item_both_ways_while_redis_holds_none_of_them_in_the_clear()
-> Test {
    let keys = key_file("channel-keyspace")?;
    let (cluster, contract) = encrypting_cluster_of_streams(&keys, false).await?;
    std::fs::remove_file(&keys)?;
    let responder = cluster.raw_client(0).await?;
    let mut session = serving(&responder, &contract, CHAT).await?;
    let caller = cluster.raw_client(0).await?;
    let mut call = caller.invoke_listing(crate::stream_capability::CALLER_WITH_STREAMS);
    let mut header = call_header(CHAT, item(UP_MARKERS[0]));
    header.initial_credits = 4;
    header.initial_credit_bytes = 1024;
    call.send(crate::stream_invocation::header_frame(header))
        .await?;
    let call_id = accepted_call_id(&mut call).await?;
    let invocation = invocation_of(&mut session).await?;
    let attempt = invocation.r#ref.clone().ok_or("no attempt")?;
    let mut stream = Stream {
        cluster,
        call,
        session,
        call_id,
        attempt,
        invocation,
        caller_node: 0,
        responder_node: 0,
    };
    stream.until_both_watch().await?;
    let launch = stream
        .cluster
        .nodes
        .first()
        .ok_or("no node")?
        .launch_token()
        .to_owned();
    for reader in [
        stream.call_id.to_string(),
        format!("{}/responder", stream.call_id),
    ] {
        stream
            .cluster
            .until_exactly_instances_asleep(0, &instance_label(STREAM_POLL_LABEL, &reader), 1)
            .await?;
    }
    let interventions = Interventions::in_dir(stream.cluster.dir().to_path_buf());
    interventions.drop_notifications(&launch, "StreamActivity")?;

    stream.caller_item(2, UP_MARKERS[1]).await?;
    until_dropped(&interventions, &launch, 1).await?;
    stream.responder_item(1, DOWN_MARKERS[0]).await?;
    until_dropped(&interventions, &launch, 2).await?;
    stream.responder_item(2, DOWN_MARKERS[1]).await?;
    until_dropped(&interventions, &launch, 3).await?;
    let held = stream.cluster.redis.keyspace_dump().await?;

    stream
        .cluster
        .advance_clock(crate::stream_items::STREAM_POLL)
        .await?;
    let up = stream.responder_reads_an_item().await?;
    let down = (
        stream.caller_reads_an_item().await?,
        stream.caller_reads_an_item().await?,
    );

    assert!(
        contains(&held, stream.call_id.to_string().as_bytes()),
        "the scan reads the keys of the call"
    );
    assert_eq!(stream.invocation.payload, Some(item(UP_MARKERS[0])));
    assert_eq!(up, (2, item(UP_MARKERS[1])));
    assert_eq!(
        down,
        ((1, item(DOWN_MARKERS[0])), (2, item(DOWN_MARKERS[1])))
    );
    for marker in UP_MARKERS.into_iter().chain(DOWN_MARKERS) {
        assert!(
            !contains(&held, marker.as_bytes()),
            "{marker} is in the keyspace in the clear while the stream is open"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_stream_over_http_delivers_every_item_as_an_event_while_redis_holds_none_of_them_in_the_clear()
-> Test {
    let keys = key_file("sse-keyspace")?;
    let (cluster, contract) = encrypting_cluster_of_streams(&keys, true).await?;
    std::fs::remove_file(&keys)?;
    let responder = cluster.raw_client(0).await?;
    let mut session = serving(&responder, &contract, WATCH).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let reading = Request::post(&format!("{url}/v1/ops/{WATCH}"))
        .bearer(&token)
        .header("accept", "text/event-stream")
        .body(JSON, br#"{"orderId":"up-marker-request"}"#.to_vec())
        .send_whatever_the_body_comes_to();
    let driving = async {
        let invocation = invocation_of(&mut session).await?;
        let attempt = invocation.r#ref.ok_or("no attempt")?;
        let call_id = attempt.call_id.clone();
        cluster
            .until_exactly_instances_live(0, &instance_label(CALL_WATCH_LABEL, &call_id), 1)
            .await?;
        cluster
            .until_exactly_instances_asleep(0, &instance_label(HTTP_POLL_LABEL, &call_id), 2)
            .await?;
        let launch = cluster
            .nodes
            .first()
            .ok_or("no node")?
            .launch_token()
            .to_owned();
        let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
        interventions.drop_notifications(&launch, "StreamActivity")?;
        for (index, marker) in DOWN_MARKERS.into_iter().enumerate() {
            session
                .send(SessionClientFrame {
                    frame: Some(session_client_frame::Frame::Item(SessionItem {
                        r#ref: Some(attempt.clone()),
                        seq: u64::try_from(index)? + 1,
                        payload: ostrel_contract_fixtures::billing_contract::pb::Invoice {
                            number: marker.to_owned(),
                        }
                        .encode_to_vec(),
                    })),
                })
                .await?;
            until_dropped(&interventions, &launch, index + 1).await?;
        }
        let held = cluster.redis.keyspace_dump().await?;
        cluster
            .advance_clock(crate::stream_items::STREAM_POLL)
            .await?;
        session.send(result_frame(&attempt, "INV-END")).await?;
        Ok::<_, Box<dyn std::error::Error>>((call_id, held))
    };
    let (answer, (call_id, held)) = bounded("the event stream", GRACE * 3, async {
        tokio::try_join!(reading, driving)
    })
    .await??;

    let body = String::from_utf8(answer.body.clone())?;
    assert_eq!(answer.status, 200, "{body}");
    assert!(
        contains(&held, call_id.as_bytes()),
        "the scan reads the keys of the call"
    );
    for (index, marker) in DOWN_MARKERS.into_iter().enumerate() {
        let event = format!(
            "id: {}\nevent: item\ndata: {{\"number\":\"{marker}\"}}\n\n",
            index + 1
        );
        assert!(body.contains(&event), "{event:?} is not in {body}");
    }
    for marker in DOWN_MARKERS.into_iter().chain(["up-marker-request"]) {
        assert!(
            !contains(&held, marker.as_bytes()),
            "{marker} is in the keyspace in the clear while the stream is open"
        );
    }
    Ok(())
}

const SIGNER: &str = "e2e-signer";

/// The body of the first request the relay saw, which is the form the SDK sent the token endpoint.
fn first_form_of(seen: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let separator = b"\r\n\r\n";
    let at = seen
        .windows(separator.len())
        .position(|window| window == separator)
        .ok_or("the relay saw no request with a body")?;
    Ok(seen
        .get(at + separator.len()..)
        .ok_or("the form is past the end of what was seen")?
        .to_vec())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_authenticates_with_private_key_jwt_and_a_replayed_assertion_is_refused() -> Test {
    let tokens = Proxy::start(Vec::new()).await?;
    let (private, public) = client_key_pair();
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_public_key(SIGNER, public),
                ],
                token_endpoint: Some(format!("{}/oauth2/token", tokens.endpoint())),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(1)
    })
    .await?;
    tokens.point_at(vec![cluster.data_address(0)]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&seen);
    tokens.observe(move |chunk| {
        capture
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(chunk);
    });
    let responder = cluster.responder(0, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let gateway: Endpoint = cluster.node(0).data_endpoint().parse()?;
    let token_endpoint: Endpoint = tokens.endpoint().parse()?;
    let signer = Client::connect(
        &Config::new(
            gateway,
            Credentials::PrivateKeyJwt {
                client_id: SIGNER.parse::<ClientId>()?,
                key: PrivateKey::from_jwk(&private)?,
            },
        )
        .with_token_endpoint(token_endpoint.serving_tokens()),
    )
    .await?;
    cluster.until_serving(&cluster.client(0).await?).await?;

    let order = "private-key-jwt";
    let completion = signer.call(issue_call(order, LONG_CALL)?).await;
    let sent = first_form_of(&seen.lock().unwrap_or_else(PoisonError::into_inner))?;
    let replay = reqwest::Client::new()
        .post(format!("{}/oauth2/token", cluster.node(0).data_endpoint()))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(sent.clone())
        .send()
        .await?;
    let status = replay.status().as_u16();
    let answer: serde_json::Value = replay.json().await?;

    assert_eq!(invoice_of(completion)?, invoice_number(order));
    assert!(
        String::from_utf8(sent)?.contains("client_assertion="),
        "the SDK sent an assertion"
    );
    assert_eq!((status, answer), (401, json!({"error": "invalid_client"})));
    Ok(())
}

const OPERATOR: &str = "e2e-operator";

/// What an audit record of `payload.viewed` says: the call, the outcome, the part and who asked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PayloadView {
    target: String,
    outcome: String,
    part: String,
    subject: String,
}

impl PayloadView {
    fn of(target: &str, outcome: &str, part: &str, subject: &str) -> Self {
        Self {
            target: target.to_owned(),
            outcome: outcome.to_owned(),
            part: part.to_owned(),
            subject: subject.to_owned(),
        }
    }
}

fn text_at(record: &serde_json::Value, pointer: &str) -> String {
    record
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn payload_views_in(
    listing: &serde_json::Value,
) -> Result<Vec<PayloadView>, Box<dyn std::error::Error>> {
    Ok(listing
        .get("items")
        .and_then(serde_json::Value::as_array)
        .ok_or("the audit lists no items")?
        .iter()
        .map(|record| PayloadView {
            target: text_at(record, "/target"),
            outcome: text_at(record, "/outcome"),
            part: text_at(record, "/details/part"),
            subject: text_at(record, "/actor/subject"),
        })
        .collect())
}

/// The `payload.viewed` records of the audit, once the node has written `count` of them: the audit log is written
/// asynchronously, so a read made right after the last view may not hold it.
async fn payload_views_once(
    cluster: &Cluster,
    count: usize,
) -> Result<Vec<PayloadView>, Box<dyn std::error::Error>> {
    let found = until("the payload views audited", GRACE, || async {
        let listing = cluster
            .admin_get(0, "/audit?action=payload.viewed")
            .await
            .ok()?;
        let views = payload_views_in(&listing.body).ok()?;
        (views.len() >= count).then_some(views)
    })
    .await?;
    Ok(found)
}

/// One node, an operator among its control principals, serving the billing contract with `Invoices/Issue`
/// inspectable and the orders contract, whose `Orders/Move` is not.
async fn cluster_with_one_inspectable_op() -> Result<Cluster, Box<dyn std::error::Error>> {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                control_principals: vec![ControlPrincipal::new(OPERATOR, ControlRole::Operator)],
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(1)
    })
    .await?;
    let inspectable = ostrel_e2e::descriptors::Contract::of(
        ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET,
    )?
    .with_op_options("Invoices", "Issue", |options| {
        options.inspectable = Some(true);
    })?;
    let pushed = cluster
        .push_everywhere(0, BILLING_PACKAGE, &inspectable.descriptor_set)
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok(cluster)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_payload_view_is_refused_for_an_op_not_inspectable_and_for_an_operator_and_audited_when_an_admin_sees_one()
-> Test {
    let cluster = cluster_with_one_inspectable_op().await?;
    let responder = cluster.responder(0, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = "inspected-order";
    let issued_call = accepted(&caller, issue_call(order, LONG_CALL)?).await?;
    let invoices_id = issued_call.call_id().to_string();
    let issued_result = issued_call.result().await;
    let moved_call = accepted(
        &caller,
        move_call(&Behaviour::Answer, "not-inspectable", LONG_CALL)?,
    )
    .await?;
    let moves_id = moved_call.call_id().to_string();
    let moved_result = moved_call.result().await;
    let operator = cluster.issuer.token(OPERATOR)?;
    let admin = cluster.admin_token()?;

    let not_inspectable = cluster
        .admin_request(
            0,
            Method::GET,
            &format!("/calls/{moves_id}/payload?part=request"),
            &admin,
            None,
        )
        .await?;
    let by_an_operator = cluster
        .admin_request(
            0,
            Method::GET,
            &format!("/calls/{invoices_id}/payload?part=request"),
            &operator,
            None,
        )
        .await?;
    let shown = cluster
        .admin_request(
            0,
            Method::GET,
            &format!("/calls/{invoices_id}/payload?part=result"),
            &admin,
            None,
        )
        .await?;
    let audited = payload_views_once(&cluster, 3).await?;

    assert_eq!(invoice_of(issued_result)?, invoice_number(order));
    assert!(
        matches!(moved_result, ostrel_sdk::Completion::Response(_)),
        "{moved_result:?}"
    );
    assert_eq!((not_inspectable.status, by_an_operator.status), (403, 403));
    assert_eq!(
        not_inspectable.body["title"],
        json!("Forbidden"),
        "{:?}",
        not_inspectable.body
    );
    assert_eq!(
        by_an_operator.body["title"],
        json!("Forbidden"),
        "{:?}",
        by_an_operator.body
    );
    assert_eq!(
        by_an_operator.body["detail"],
        json!("inspecting a payload needs the admin role")
    );
    assert_eq!(shown.status, 200, "{:?}", shown.body);
    assert_eq!(
        shown.body,
        json!({"callId": invoices_id, "part": "result", "payload": {"number": invoice_number(order)}})
    );
    let mut records = audited;
    records.sort();
    let mut expected = vec![
        PayloadView::of(&moves_id, "denied", "request", "e2e-admin"),
        PayloadView::of(&invoices_id, "denied", "request", OPERATOR),
        PayloadView::of(&invoices_id, "accepted", "result", "e2e-admin"),
    ];
    expected.sort();
    assert_eq!(records, expected);
    Ok(())
}

/// The detail code of an outcome of a call whose payload key is unavailable.
const KEY_UNAVAILABLE: &str = "KEY_UNAVAILABLE";

/// What a call that ended without an answer from a Responder came to.
fn ended_with(
    done: &ostrel_gateway_proto::ostrel::gateway::v1::Final,
) -> Result<(OutcomeCode, i32, String), Box<dyn std::error::Error>> {
    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    Ok((
        outcome.code(),
        outcome.executed,
        outcome.detail_code.clone(),
    ))
}

/// Gives the Session a credit for each held call; of them only the other tenant's is delivered, and the Responder
/// answers it. Answers what it was given and how the call ended.
async fn serve_only_the_other_tenant(
    session: &mut Session,
    reg_id: &str,
    call: &mut kms_support::Sent,
) -> Result<
    (
        ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
        ostrel_gateway_proto::ostrel::gateway::v1::Final,
    ),
    Box<dyn std::error::Error>,
> {
    grant_credits(session, reg_id, 3).await?;
    let session_server_frame::Frame::Invocation(served) = next_frame(session).await? else {
        return Err("the session was given no invocation of the other tenant".into());
    };
    session
        .send(pass_result(
            served.r#ref.as_ref().ok_or("no attempt")?,
            "globex-answer",
        ))
        .await?;
    Ok((served.clone(), final_of(&mut call.stream).await?))
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: its calls share the cluster, the Sessions and the clock"
)]
async fn a_disabled_tenant_key_makes_only_that_tenants_calls_end_key_unavailable_within_the_dek_cache_ttl()
-> Test {
    let idp = Issuer::start().await?;
    let kms = FakeKms::start().await;
    let cluster = kms_support::cluster_sealing_with_kms(1, &idp, &kms).await?;
    let launch = cluster.node(0).launch_token().to_owned();
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) = register(
        &mut session,
        Register {
            ops: vec![Passports::VOUCH.to_owned()],
            ..passports_registration("pass", "pass", 8)
        },
    )
    .await?
    else {
        return Err("the registration was refused".into());
    };
    let mut greeter = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(greeter_registered) = register(
        &mut greeter,
        Register {
            ops: vec![Passports::GREET.to_owned()],
            ..passports_registration("greeter", "greeter", 1)
        },
    )
    .await?
    else {
        return Err("the registration of the second Responder was refused".into());
    };

    let mut first_acme =
        kms_support::vouch(&cluster, &idp, 0, kms_support::ACME, "acme-before").await?;
    let mut read_late =
        kms_support::greet(&cluster, &idp, 0, kms_support::ACME, "acme-read-late").await?;
    kms.disable_key("key-acme");
    assert_eq!(
        kms.requests(&launch, KmsOperation::Decrypt),
        0,
        "the node opens and seals with the data keys it holds"
    );
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let session_server_frame::Frame::Invocation(first) = next_frame(&mut session).await? else {
        return Err("the session was given no invocation".into());
    };
    session
        .send(pass_result(
            first.r#ref.as_ref().ok_or("no attempt")?,
            "answer",
        ))
        .await?;
    let before_the_ttl = final_of(&mut first_acme.stream).await?;
    let mut held_acme =
        kms_support::vouch(&cluster, &idp, 0, kms_support::ACME, "acme-held").await?;
    let mut globex =
        kms_support::vouch(&cluster, &idp, 0, kms_support::GLOBEX, "globex-held").await?;
    kms_support::until_watched(&cluster, 0, &held_acme).await?;
    kms_support::until_watched(&cluster, 0, &globex).await?;

    cluster
        .advance_clock(kms_support::DEK_CACHE_TTL.saturating_sub(std::time::Duration::from_secs(1)))
        .await?;
    heartbeat_acked(&mut session).await?;
    heartbeat_acked(&mut greeter).await?;
    grant_credits(&mut greeter, &greeter_registered.reg_id, 1).await?;
    let session_server_frame::Frame::Invocation(read_late_served) =
        next_frame(&mut greeter).await?
    else {
        return Err("the second Responder was given no invocation".into());
    };
    greeter
        .send(pass_result(
            read_late_served.r#ref.as_ref().ok_or("no attempt")?,
            "late-answer",
        ))
        .await?;
    let read_late_done = final_of(&mut read_late.stream).await?;
    assert_eq!(
        kms.requests(&launch, KmsOperation::Decrypt),
        0,
        "a second short of the TTL, a payload sealed at the start is opened with the cached key"
    );
    let sealed_just_before =
        kms_support::vouch(&cluster, &idp, 0, kms_support::ACME, "acme-sealed-late").await?;
    assert_eq!(
        kms.requests(&launch, KmsOperation::Decrypt),
        0,
        "a second short of the TTL, KMS has not been asked again"
    );
    cluster
        .advance_clock(std::time::Duration::from_secs(2))
        .await?;
    heartbeat_acked(&mut session).await?;

    let refused =
        kms_support::refused_vouch(&cluster, &idp, kms_support::ACME, "acme-after").await?;
    let (served, globex_done) =
        serve_only_the_other_tenant(&mut session, &registered.reg_id, &mut globex).await?;
    let globex_after =
        kms_support::vouch(&cluster, &idp, 0, kms_support::GLOBEX, "globex-after").await?;

    let held_done = final_of(&mut held_acme.stream).await?;

    assert_eq!(
        before_the_ttl.outcome.ok_or("no outcome")?.code(),
        OutcomeCode::Ok,
        "before the TTL passes, the cached data key still serves the disabled tenant"
    );
    assert_eq!(first.payload, Some(visit("acme-before")));
    assert_eq!(
        read_late_served.payload,
        Some(visit("acme-read-late")),
        "a payload is opened intact with the cached data key a second short of the TTL"
    );
    assert_eq!(
        read_late_done.outcome.ok_or("no outcome")?.code(),
        OutcomeCode::Ok,
        "the disabled tenant's call is answered a second short of the TTL"
    );
    let (code, _executed, detail_code) = ended_with(&held_done)?;
    assert_eq!(
        (code, detail_code.as_str()),
        (OutcomeCode::Internal, KEY_UNAVAILABLE),
        "a call held across the TTL of the disabled tenant ends at delivery"
    );
    assert!(
        !sealed_just_before.id.is_empty(),
        "a call is sealed with the cached data key until the TTL has passed"
    );
    assert_eq!(
        ended_with(&refused)?,
        (
            OutcomeCode::Internal,
            Executed::No as i32,
            KEY_UNAVAILABLE.to_owned()
        ),
        "a new call of the disabled tenant is refused before it is executed"
    );
    assert_eq!(
        served.payload,
        Some(visit("globex-held")),
        "the other tenant's call is delivered intact"
    );
    assert_eq!(
        globex_done.outcome.ok_or("no outcome")?.code(),
        OutcomeCode::Ok
    );
    assert!(
        !globex_after.id.is_empty(),
        "the other tenant's new call is accepted"
    );
    Ok(())
}

const OPS_OF_THE_CLUSTER: [&str; 2] = [Passports::GREET, Passports::VOUCH];
const TENANTS_OF_THE_CLUSTER: [&str; 2] = [kms_support::ACME, kms_support::GLOBEX];
const CALLS_PER_PERIOD: usize = 500;
const CALLS_AT_ONCE: usize = 50;

/// Sends the calls numbered `numbers` in groups that are all admitted before any is answered, then answers each
/// group through the Session and reads every Final. Call `n` goes to node `n % 2`, uses the op `(n / 2) % 2` and
/// the user of the tenant `(n / 4) % 2`, so each node sees each of the four scopes in each group of eight.
async fn answered_calls(
    cluster: &Cluster,
    callers: &[RawClient; 2],
    tokens: &[String; 2],
    session: &mut Session,
    reg_id: &str,
    numbers: std::ops::Range<usize>,
) -> Test {
    for group in numbers.clone().step_by(CALLS_AT_ONCE) {
        let size = (numbers.end - group).min(CALLS_AT_ONCE);
        grant_credits(session, reg_id, u32::try_from(size)?).await?;
        heartbeat_acked(session).await?;
        cluster
            .until_credits_advertised(Passports::GREET, 1)
            .await?;
        let mut streams = Vec::new();
        for number in group..group + size {
            let caller = callers.get(number % 2).ok_or("no caller")?;
            let op = OPS_OF_THE_CLUSTER.get((number / 2) % 2).ok_or("no op")?;
            let token = tokens.get((number / 4) % 2).ok_or("no tenant")?;
            let mut stream = caller.invoke();
            stream
                .send(kms_support::call_header(
                    op,
                    token,
                    &format!("visit-{number}"),
                )?)
                .await?;
            accepted_call_id(&mut stream).await?;
            streams.push(stream);
        }
        let mut acknowledged = 0;
        for _answered in &streams {
            let invocation = loop {
                let frame = next_frame(session).await?;
                if let session_server_frame::Frame::Invocation(invocation) = frame {
                    break invocation;
                }
                if !matches!(frame, session_server_frame::Frame::ResultAck(_)) {
                    return Err(format!("the session was given {frame:?}, no invocation").into());
                }
                acknowledged += 1;
            };
            session
                .send(pass_result(
                    invocation.r#ref.as_ref().ok_or("no attempt")?,
                    "answer",
                ))
                .await?;
        }
        // The capacity of an answered attempt is free once the node has booked its result, which its
        // acknowledgement says; credits granted before that are refused as more than the capacity leaves free,
        // and the calls of the next group would wait for credits that were never given.
        while acknowledged < size {
            let frame = next_frame(session).await?;
            if !matches!(frame, session_server_frame::Frame::ResultAck(_)) {
                return Err(format!("the session was given {frame:?}, no result ack").into());
            }
            acknowledged += 1;
        }
        for stream in &mut streams {
            let done = final_of(stream).await?;
            assert_eq!(done.outcome.ok_or("no outcome")?.code(), OutcomeCode::Ok);
        }
    }
    Ok(())
}

/// The requests of `operation` a node counts in `ostrel_kms_requests_total`, of every outcome.
async fn counted_by_the_node(
    cluster: &Cluster,
    node: usize,
    operation: &str,
) -> Result<u64, Box<dyn std::error::Error>> {
    let rendered = cluster.node(node).metrics().await?;
    let label = format!("operation=\"{operation}\"");
    let mut total = 0;
    for line in rendered
        .lines()
        .filter(|line| line.starts_with("ostrel_kms_requests_total{") && line.contains(&label))
    {
        let (_series, value) = line.rsplit_once(' ').ok_or("a series with no value")?;
        total += value.parse::<u64>()?;
    }
    Ok(total)
}

#[tokio::test(flavor = "multi_thread")]
async fn kms_calls_per_node_are_one_generate_per_scope_per_rotation_and_one_decrypt_per_dek_seen()
-> Test {
    let idp = Issuer::start().await?;
    let kms = FakeKms::start().await;
    let section = kms_support::shared_key_crypto_section(std::time::Duration::from_hours(1));
    let cluster = kms_support::cluster_with_crypto(2, &idp, &kms, section).await?;
    let callers = [cluster.raw_client(0).await?, cluster.raw_client(1).await?];
    let tokens = [
        kms_support::user_of(&idp, TENANTS_OF_THE_CLUSTER[0])?,
        kms_support::user_of(&idp, TENANTS_OF_THE_CLUSTER[1])?,
    ];
    let mut session = open(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) = register(
        &mut session,
        passports_registration("pass", "pass", u32::try_from(CALLS_AT_ONCE)?),
    )
    .await?
    else {
        return Err("the registration was refused".into());
    };
    let rotations = 2;

    for period in 0..rotations {
        let first = period * CALLS_PER_PERIOD;
        answered_calls(
            &cluster,
            &callers,
            &tokens,
            &mut session,
            &registered.reg_id,
            first..first + CALLS_PER_PERIOD,
        )
        .await?;
        for _half in 0..2 {
            cluster.advance_clock(kms_support::DEK_MAX_AGE / 2).await?;
            heartbeat_acked(&mut session).await?;
        }
    }

    let scopes = OPS_OF_THE_CLUSTER.len() * TENANTS_OF_THE_CLUSTER.len();
    let generated = u64::try_from(scopes * rotations)?;
    for node in 0..2 {
        let launch = cluster.node(node).launch_token().to_owned();
        let made = kms.requests(&launch, KmsOperation::GenerateDataKey);
        let opened = kms.requests(&launch, KmsOperation::Decrypt);
        assert_eq!(
            made, generated,
            "node {node}: one GenerateDataKey per scope sealed per rotation"
        );
        assert_eq!(
            opened, generated,
            "node {node}: one Decrypt per data key of the other node it opened"
        );
        assert_eq!(
            counted_by_the_node(&cluster, node, "generate_data_key").await?,
            made,
            "node {node}: ostrel_kms_requests_total counts the GenerateDataKey requests the fake received"
        );
        assert_eq!(
            counted_by_the_node(&cluster, node, "decrypt").await?,
            opened,
            "node {node}: ostrel_kms_requests_total counts the Decrypt requests the fake received"
        );
    }
    Ok(())
}

const MASTER_ONE: &str = "master-key-one";
const MASTER_TWO: &str = "master-key-two";

fn master_keys(entries: &[(&str, &str, u8)]) -> String {
    use base64::Engine as _;
    let keys: Vec<serde_json::Value> = entries
        .iter()
        .map(|(id, status, byte)| {
            json!({
                "id": id,
                "status": status,
                "key": base64::engine::general_purpose::STANDARD.encode([*byte; 32]),
            })
        })
        .collect();
    json!({ "keys": keys }).to_string()
}

fn occurrences(haystack: &[u8], needle: &str) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle.as_bytes())
        .count()
}

/// Restarts `node` as the operator of a rolling restart does: it drains, and a new one starts on the keys file
/// as it is now.
async fn restarted(cluster: &mut Cluster, node: usize) -> Test {
    cluster.node(node).terminate()?;
    cluster.replace_drained_node(node).await?;
    Ok(())
}

async fn registered_on(
    cluster: &Cluster,
    node: usize,
) -> Result<(Session, String), Box<dyn std::error::Error>> {
    let mut session = open(&cluster.raw_client(node).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 8)).await?
    else {
        return Err("the registration was refused".into());
    };
    Ok((session, registered.reg_id))
}

/// The request payload and attempt of the next invocation of `session`, answered at once.
async fn answered_invocation(session: &mut Session) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    // The acknowledgement of a result answered just before may come first: it is not what is waited for.
    let invocation = loop {
        let frame = next_frame(session).await?;
        if let session_server_frame::Frame::Invocation(invocation) = frame {
            break invocation;
        }
        if !matches!(frame, session_server_frame::Frame::ResultAck(_)) {
            return Err(format!("the session was given no invocation but {frame:?}").into());
        }
    };
    session
        .send(pass_result(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "answer",
        ))
        .await?;
    Ok(invocation.payload.ok_or("no request payload")?)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_master_key_is_rotated_by_two_rolling_restarts_with_calls_open_throughout() -> Test {
    let idp = Issuer::start().await?;
    let keys = key_file("master-rotation")?;
    let write_keys = |entries: &[(&str, &str, u8)]| std::fs::write(&keys, master_keys(entries));
    write_keys(&[(MASTER_ONE, "active", 7)])?;
    let section = crypto_section(&keys);
    let mut cluster = kms_support::cluster_serving_passports(2, &idp, section, None).await?;
    let (mut session, reg_id) = registered_on(&cluster, 0).await?;

    let mut first = kms_support::vouch(
        &cluster,
        &idp,
        0,
        kms_support::ACME,
        "call-sealed-under-one",
    )
    .await?;
    write_keys(&[(MASTER_ONE, "active", 7), (MASTER_TWO, "decrypt_only", 8)])?;
    restarted(&mut cluster, 1).await?;
    grant_credits(&mut session, &reg_id, 1).await?;
    let delivered = answered_invocation(&mut session).await?;
    let first_done = final_of(&mut first.stream).await?;
    assert_eq!(delivered, visit("call-sealed-under-one"));
    assert_eq!(
        first_done.outcome.ok_or("no outcome")?.code(),
        OutcomeCode::Ok
    );

    drop(session);
    restarted(&mut cluster, 0).await?;
    let (mut session, reg_id) = registered_on(&cluster, 0).await?;
    let mut second = kms_support::vouch(
        &cluster,
        &idp,
        0,
        kms_support::ACME,
        "call-sealed-under-one-again",
    )
    .await?;
    write_keys(&[(MASTER_TWO, "active", 8), (MASTER_ONE, "decrypt_only", 7)])?;
    restarted(&mut cluster, 1).await?;

    let before = cluster.redis.keyspace_dump().await?;
    let mut third = kms_support::vouch(
        &cluster,
        &idp,
        1,
        kms_support::ACME,
        "call-sealed-under-two",
    )
    .await?;
    let after = cluster.redis.keyspace_dump().await?;
    assert!(
        occurrences(&before, MASTER_ONE) > 0,
        "a stored data key names the master key that wrapped it"
    );
    assert_eq!(occurrences(&before, MASTER_TWO), 0);
    assert!(
        occurrences(&after, MASTER_TWO) > 0,
        "a call accepted by the node with the new active key is sealed under a data key wrapped by it"
    );
    assert_eq!(
        occurrences(&after, MASTER_ONE),
        occurrences(&before, MASTER_ONE),
        "the demoted key wraps no new data key"
    );

    grant_credits(&mut session, &reg_id, 2).await?;
    let mut delivered = vec![
        answered_invocation(&mut session).await?,
        answered_invocation(&mut session).await?,
    ];
    delivered.sort();
    let mut expected = vec![
        visit("call-sealed-under-one-again"),
        visit("call-sealed-under-two"),
    ];
    expected.sort();
    assert_eq!(
        delivered, expected,
        "the node that still has the old key active opens the call sealed under the new one, as a decrypt_only key"
    );
    for done in [
        final_of(&mut second.stream).await?,
        final_of(&mut third.stream).await?,
    ] {
        assert_eq!(done.outcome.ok_or("no outcome")?.code(), OutcomeCode::Ok);
    }
    std::fs::remove_file(&keys)?;
    Ok(())
}

const VOUCH_REQUEST: u8 = 1;
const VOUCH_RESULT: u8 = 2;
const VOUCH_NOTE: u8 = 3;
const VOUCH_SUBJECT: u8 = 4;
const BOOK_REQUEST: u8 = 5;
const BOOK_ERROR: u8 = 6;
const BOOK_NOTE: u8 = 7;
const BOOK_SUBJECT: u8 = 8;
const WATCH_REQUEST: u8 = 9;
const WATCH_ITEMS: [u8; 2] = [10, 11];
const WATCH_RESULT: u8 = 12;
const WATCH_NOTE: u8 = 13;
const CHAT_REQUEST: u8 = 14;
const CHAT_UP: u8 = 15;
const CHAT_DOWN: [u8; 2] = [16, 17];
const CHAT_RESULT: u8 = 18;
const CHAT_NOTE: u8 = 19;
const CHAT_SUBJECT: u8 = 20;
const NOTICE_REQUEST: u8 = 21;
const NOTICE_RESULT: u8 = 22;
const NOTICE_NOTE: u8 = 23;
const NOTICE_SUBJECT: u8 = 24;

fn marked(number: u8) -> String {
    sealed_patterns::marker(number)
}

fn invoice_item(number: &str) -> Vec<u8> {
    ostrel_contract_fixtures::billing_contract::pb::Invoice {
        number: number.to_owned(),
    }
    .encode_to_vec()
}

fn item_frame(
    attempt: &ostrel_gateway_proto::ostrel::gateway::v1::AttemptRef,
    seq: u64,
    number: &str,
) -> SessionClientFrame {
    SessionClientFrame {
        frame: Some(session_client_frame::Frame::Item(SessionItem {
            r#ref: Some(attempt.clone()),
            seq,
            payload: invoice_item(number),
        })),
    }
}

/// The next item the caller of a streaming call is sent, past the keepalives.
async fn an_item_for_the_caller(
    call: &mut Invoke,
) -> Result<(u64, Vec<u8>), Box<dyn std::error::Error>> {
    loop {
        match call.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(InvokeFrame::Keepalive(_)) => {}
            Some(InvokeFrame::Item(item)) => return Ok((item.seq, item.payload)),
            other => return Err(format!("the caller was sent {other:?}, not an item").into()),
        }
    }
}

/// What every call was handed and told, and what Redis held while all of them were in flight and once all were done.
struct EveryPattern {
    held: Vec<u8>,
    ids: Vec<String>,
    vouch_invocation: ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
    vouch_done: ostrel_gateway_proto::ostrel::gateway::v1::Final,
    book_invocation: ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
    book_done: ostrel_gateway_proto::ostrel::gateway::v1::Final,
    watch_invocation: ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
    chat_invocation: ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
    chat_up: (u64, Vec<u8>),
    chat_down: [(u64, Vec<u8>); 2],
    chat_done: ostrel_gateway_proto::ostrel::gateway::v1::Final,
    notice_invocation: ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
    notice_done: ostrel_gateway_proto::ostrel::gateway::v1::Final,
}

/// The user tokens of the calls of every pattern.
struct Tokens {
    vouch: String,
    book: String,
    chat: String,
    notice: String,
}

/// A run of the call of every pattern: what each was handed and told, the answer of the HTTP stream, and what
/// Redis held at the end.
struct EveryRun {
    observed: EveryPattern,
    answer: ostrel_e2e::http_client::HttpAnswer,
    body: String,
    kept: Vec<u8>,
    tokens: Tokens,
}

/// A call of every pattern on a cluster that encrypts under the key file `keys`, or encrypts nothing where there
/// is none, driven as the scenarios below tell it.
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: its calls share the cluster, the Sessions and the held streams"
)]
async fn run_every_pattern(
    keys: Option<&std::path::Path>,
) -> Result<EveryRun, Box<dyn std::error::Error>> {
    let idp = Issuer::start().await?;
    let (cluster, contracts) = sealed_patterns::cluster_of_every_pattern(keys, &idp).await?;
    if let Some(keys) = keys {
        std::fs::remove_file(keys)?;
    }
    let vouch_token = user_token(&idp, &marked(VOUCH_SUBJECT))?;
    let book_token = user_token(&idp, &marked(BOOK_SUBJECT))?;
    let chat_token = user_token(&idp, &marked(CHAT_SUBJECT))?;
    let notice_token = user_token(&idp, &marked(NOTICE_SUBJECT))?;

    let streaming = cluster.raw_client(0).await?;
    let mut watch_session = serving(&streaming, &contracts.billing, WATCH).await?;
    cluster.until_credits_advertised(WATCH, 1).await?;
    let url = web_url(&cluster)?;
    let client = client_token(&cluster).await?;
    let reading = Request::post(&format!("{url}/v1/ops/{WATCH}"))
        .bearer(&client)
        .header("accept", "text/event-stream")
        .header(sealed_patterns::METADATA_KEY, &marked(WATCH_NOTE))
        .body(
            JSON,
            format!(r#"{{"orderId":"{}"}}"#, marked(WATCH_REQUEST)).into_bytes(),
        )
        .send_whatever_the_body_comes_to();

    let driving = async {
        let caller = cluster.raw_client(0).await?;

        let mut passports = open(&cluster.raw_client(1).await?).await?;
        let Answer::Registered(passports_registered) =
            register(&mut passports, passports_registration("pass", "pass", 1)).await?
        else {
            return Err("the registration of Passports was refused".into());
        };
        let mut vouch = caller.invoke();
        vouch
            .send(header_frame(sealed_patterns::sealed(
                header_for(Passports::VOUCH, &marked(VOUCH_REQUEST), &vouch_token),
                &marked(VOUCH_NOTE),
            )?))
            .await?;
        let vouch_id = accepted_call_id(&mut vouch).await?;

        let mut forms = HoldingResponder::serving_contract_on(
            &cluster,
            2,
            &[Bookings::HOLD],
            1,
            &contracts.forms,
        )
        .await?;
        cluster.until_credits_advertised(Bookings::HOLD, 1).await?;
        let mut book = caller.invoke();
        book.send(header_frame(sealed_patterns::sealed(
            CallHeader {
                on_behalf_of: book_token.clone(),
                ..call_header(
                    Bookings::HOLD,
                    booking(&marked(BOOK_REQUEST)).encode_to_vec(),
                )
            },
            &marked(BOOK_NOTE),
        )?))
        .await?;
        let book_id = accepted_call_id(&mut book).await?;
        let book_invocation = forms.invocation().await?;

        let watch_invocation = invocation_of(&mut watch_session).await?;
        let watch_attempt = watch_invocation.r#ref.clone().ok_or("no attempt")?;
        let watch_id = watch_attempt.call_id.clone();
        cluster
            .until_exactly_instances_live(0, &instance_label(CALL_WATCH_LABEL, &watch_id), 1)
            .await?;
        cluster
            .until_exactly_instances_asleep(0, &instance_label(HTTP_POLL_LABEL, &watch_id), 2)
            .await?;

        let mut chat_session = serving(&streaming, &contracts.billing, CHAT).await?;
        cluster.until_credits_advertised(CHAT, 1).await?;
        let mut chat = caller.invoke_listing(crate::stream_capability::CALLER_WITH_STREAMS);
        let mut chat_header = sealed_patterns::sealed(
            CallHeader {
                on_behalf_of: chat_token.clone(),
                ..call_header(CHAT, item(&marked(CHAT_REQUEST)))
            },
            &marked(CHAT_NOTE),
        )?;
        chat_header.initial_credits = 4;
        chat_header.initial_credit_bytes = 1024;
        chat.send(crate::stream_invocation::header_frame(chat_header))
            .await?;
        let chat_id = accepted_call_id(&mut chat).await?;
        let chat_invocation = invocation_of(&mut chat_session).await?;
        let chat_attempt = chat_invocation.r#ref.clone().ok_or("no attempt")?;
        cluster
            .until_exactly_instances_live(0, &instance_label(CALL_WATCH_LABEL, &chat_id), 1)
            .await?;
        cluster
            .until_exactly_instances_live(
                0,
                &instance_label(CALL_WATCH_LABEL, &format!("{chat_id}/responder")),
                1,
            )
            .await?;
        for reader in [chat_id.to_string(), format!("{chat_id}/responder")] {
            cluster
                .until_exactly_instances_asleep(0, &instance_label(STREAM_POLL_LABEL, &reader), 1)
                .await?;
        }

        let mut notices = open(&cluster.raw_client(2).await?).await?;
        let Answer::Registered(notices_registered) = register(
            &mut notices,
            Register {
                reg_ref: "notices".to_owned(),
                group: "east".to_owned(),
                ops: vec![Notices::ANNOUNCE.to_owned()],
                capacity: 1,
                descriptor_set: contracts.notices.descriptor_set.clone(),
                descriptor_hash: contracts.notices.content_hash.clone(),
                ..Register::default()
            },
        )
        .await?
        else {
            return Err("the registration of Notices was refused".into());
        };
        grant_credits(&mut notices, &notices_registered.reg_id, 1).await?;
        cluster
            .until_credits_advertised(Notices::ANNOUNCE, 1)
            .await?;
        let mut notice = caller.invoke();
        notice
            .send(header_frame(sealed_patterns::sealed(
                CallHeader {
                    on_behalf_of: notice_token.clone(),
                    type_name: "acme.broadcast.v1.Notice".to_owned(),
                    ..call_header(
                        Notices::ANNOUNCE,
                        broadcast_contract::pb::Notice {
                            notice_id: marked(NOTICE_REQUEST),
                        }
                        .encode_to_vec(),
                    )
                },
                &marked(NOTICE_NOTE),
            )?))
            .await?;
        let notice_id = accepted_call_id(&mut notice).await?;
        let notice_invocation = invocation_of(&mut notices).await?;

        let launch = cluster.node(0).launch_token().to_owned();
        let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
        interventions.drop_notifications(&launch, "StreamActivity")?;
        let mut dropped = 0;
        for (index, number) in WATCH_ITEMS.into_iter().enumerate() {
            let seq = u64::try_from(index)? + 1;
            watch_session
                .send(item_frame(&watch_attempt, seq, &marked(number)))
                .await?;
            dropped += 1;
            until_dropped(&interventions, &launch, dropped).await?;
        }
        chat.send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Item(Item {
                seq: 2,
                payload: item(&marked(CHAT_UP)),
            })),
        })
        .await?;
        dropped += 1;
        until_dropped(&interventions, &launch, dropped).await?;
        for (index, number) in CHAT_DOWN.into_iter().enumerate() {
            let seq = u64::try_from(index)? + 1;
            chat_session
                .send(SessionClientFrame {
                    frame: Some(session_client_frame::Frame::Item(SessionItem {
                        r#ref: Some(chat_attempt.clone()),
                        seq,
                        payload: item(&marked(number)),
                    })),
                })
                .await?;
            dropped += 1;
            until_dropped(&interventions, &launch, dropped).await?;
        }
        let held = cluster.redis.keyspace_dump().await?;

        grant_credits(&mut passports, &passports_registered.reg_id, 1).await?;
        let vouch_invocation = invocation_of(&mut passports).await?;
        passports
            .send(pass_result(
                vouch_invocation.r#ref.as_ref().ok_or("no attempt")?,
                &marked(VOUCH_RESULT),
            ))
            .await?;
        forms
            .refuse_saying(
                book_invocation.r#ref.as_ref().ok_or("no attempt")?,
                &marked(BOOK_ERROR),
                "plain-message",
            )
            .await?;
        cluster
            .advance_clock(crate::stream_items::STREAM_POLL)
            .await?;
        let session_server_frame::Frame::Item(up) = next_frame(&mut chat_session).await? else {
            return Err("the Responder was sent no item".into());
        };
        let chat_up = (up.seq, up.payload);
        let chat_down = [
            an_item_for_the_caller(&mut chat).await?,
            an_item_for_the_caller(&mut chat).await?,
        ];
        chat_session
            .send(result_frame(&chat_attempt, &marked(CHAT_RESULT)))
            .await?;
        watch_session
            .send(result_frame(&watch_attempt, &marked(WATCH_RESULT)))
            .await?;
        notices
            .send(crate::session::frame(session_client_frame::Frame::Result(
                WireResult {
                    r#ref: notice_invocation.r#ref.clone(),
                    result: Some(wire_result::Result::Payload(
                        broadcast_contract::pb::Receipt {
                            number: marked(NOTICE_RESULT),
                        }
                        .encode_to_vec(),
                    )),
                },
            )))
            .await?;

        let vouch_done = final_of(&mut vouch).await?;
        let book_done = final_of(&mut book).await?;
        let chat_done = final_of(&mut chat).await?;
        let notice_done = broadcast_final_of(&mut notice).await?;
        Ok::<_, Box<dyn std::error::Error>>(EveryPattern {
            held,
            ids: vec![
                vouch_id.to_string(),
                book_id.to_string(),
                chat_id.to_string(),
                notice_id.to_string(),
                watch_id,
            ],
            vouch_invocation,
            vouch_done,
            book_invocation,
            book_done,
            watch_invocation,
            chat_invocation,
            chat_up,
            chat_down,
            chat_done,
            notice_invocation,
            notice_done,
        })
    };
    let (answer, observed) = bounded(
        "the call of every pattern",
        GRACE * 12,
        Box::pin(async { tokio::try_join!(reading, driving) }),
    )
    .await??;
    let body = String::from_utf8(answer.body.clone())?;
    let kept = cluster.redis.keyspace_dump().await?;
    Ok(EveryRun {
        observed,
        answer,
        body,
        kept,
        tokens: Tokens {
            vouch: vouch_token,
            book: book_token,
            chat: chat_token,
            notice: notice_token,
        },
    })
}

/// Every protected field of the call of every pattern, as the scan names it.
fn every_field(tokens: &Tokens) -> Result<Vec<Field>, Box<dyn std::error::Error>> {
    Ok(vec![
        Field::new("the request of the unary call", &marked(VOUCH_REQUEST)),
        Field::new("the result of the unary call", &marked(VOUCH_RESULT)),
        Field::new("the metadata of the unary call", &marked(VOUCH_NOTE)),
        Field::attribute(
            "the user attribute of the unary call",
            plain_subject_attribute(&marked(VOUCH_SUBJECT))?,
        ),
        Field::token("the forwarded token of the unary call", &tokens.vouch),
        Field::new(
            "the request of the declared-error call",
            &marked(BOOK_REQUEST),
        ),
        Field::new("the declared error", &marked(BOOK_ERROR)),
        Field::new(
            "the metadata of the declared-error call",
            &marked(BOOK_NOTE),
        ),
        Field::attribute(
            "the user attribute of the declared-error call",
            plain_subject_attribute(&marked(BOOK_SUBJECT))?,
        ),
        Field::token(
            "the forwarded token of the declared-error call",
            &tokens.book,
        ),
        Field::new("the request of the request stream", &marked(WATCH_REQUEST)),
        Field::new(
            "the first item of the request stream",
            &marked(WATCH_ITEMS[0]),
        ),
        Field::new(
            "the second item of the request stream",
            &marked(WATCH_ITEMS[1]),
        ),
        Field::new("the result of the request stream", &marked(WATCH_RESULT)),
        Field::new("the metadata of the request stream", &marked(WATCH_NOTE)),
        Field::new("the request of the channel", &marked(CHAT_REQUEST)),
        Field::new("the item of the channel to the Responder", &marked(CHAT_UP)),
        Field::new(
            "the first item of the channel to the caller",
            &marked(CHAT_DOWN[0]),
        ),
        Field::new(
            "the second item of the channel to the caller",
            &marked(CHAT_DOWN[1]),
        ),
        Field::new("the result of the channel", &marked(CHAT_RESULT)),
        Field::new("the metadata of the channel", &marked(CHAT_NOTE)),
        Field::attribute(
            "the user attribute of the channel",
            plain_subject_attribute(&marked(CHAT_SUBJECT))?,
        ),
        Field::token("the forwarded token of the channel", &tokens.chat),
        Field::new("the request of the Broadcast", &marked(NOTICE_REQUEST)),
        Field::new("the result of the Broadcast", &marked(NOTICE_RESULT)),
        Field::new("the metadata of the Broadcast", &marked(NOTICE_NOTE)),
        Field::attribute(
            "the user attribute of the Broadcast",
            plain_subject_attribute(&marked(NOTICE_SUBJECT))?,
        ),
        Field::token("the forwarded token of the Broadcast", &tokens.notice),
    ])
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_key_provider_the_scan_finds_every_protected_field_of_every_pattern_in_the_clear()
-> Test {
    let run = Box::pin(run_every_pattern(None)).await?;
    let seen = [run.observed.held.as_slice(), run.kept.as_slice()].concat();

    let mut not_found = Vec::new();
    for field in every_field(&run.tokens)? {
        if sealed_patterns::readable_of(&seen, &field).is_empty() {
            not_found.push(field.what);
        }
    }
    assert_eq!(
        not_found,
        ["the request of the channel"],
        "the scan finds each field of the encrypting run but the request of the channel, which is the first item of \
         its up stream and is read out of Redis, and trimmed, when the Responder is handed it"
    );
    assert_eq!(run.answer.status, 200, "{}", run.body);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: its calls share the cluster, the Sessions and the held streams"
)]
async fn with_encryption_on_nothing_of_an_ops_payloads_is_readable_in_redis_request_result_declared_error_stream_item_metadata_forwarded_token()
-> Test {
    let keys = key_file("every-pattern")?;
    let EveryRun {
        observed,
        answer,
        body,
        kept,
        tokens,
    } = Box::pin(run_every_pattern(Some(&keys))).await?;
    for id in &observed.ids {
        assert!(
            contains(&observed.held, id.as_bytes()),
            "the scan reads the record of the call {id}"
        );
    }
    let fields = every_field(&tokens)?;
    let mut readable = Vec::new();
    for (when, dump) in [
        ("while every call is in flight", &observed.held),
        ("once every call is done", &kept),
    ] {
        for field in &fields {
            readable.extend(
                sealed_patterns::readable_of(dump, field)
                    .into_iter()
                    .map(|seen| format!("{when}: {seen}")),
            );
        }
    }
    assert_eq!(readable, Vec::<String>::new());

    assert_eq!(
        observed.vouch_invocation.payload,
        Some(visit(&marked(VOUCH_REQUEST)))
    );
    assert_eq!(observed.vouch_invocation.forwarded_token, tokens.vouch);
    assert_eq!(
        observed.vouch_invocation.metadata,
        [(sealed_patterns::METADATA_KEY.to_owned(), marked(VOUCH_NOTE))].into()
    );
    assert_eq!(
        observed
            .vouch_done
            .outcome
            .as_ref()
            .ok_or("no outcome")?
            .code(),
        OutcomeCode::Ok
    );
    assert_eq!(
        observed.vouch_done.payload,
        crate::user_support::pass(&marked(VOUCH_RESULT))
    );

    assert_eq!(
        observed.book_invocation.payload,
        Some(booking(&marked(BOOK_REQUEST)).encode_to_vec())
    );
    assert_eq!(observed.book_invocation.forwarded_token, tokens.book);
    assert_eq!(
        observed.book_invocation.metadata,
        [(sealed_patterns::METADATA_KEY.to_owned(), marked(BOOK_NOTE))].into()
    );
    let refused = observed.book_done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(refused.code(), OutcomeCode::AppError);
    assert_eq!(
        refused.app_error,
        Some(AppError {
            r#type: "acme.forms.v1.Refused".to_owned(),
            payload: pb::Refused {
                reason: marked(BOOK_ERROR),
            }
            .encode_to_vec(),
            retryable: false,
            message: "plain-message".to_owned(),
        })
    );

    assert_eq!(
        observed.watch_invocation.payload,
        Some(item(&marked(WATCH_REQUEST)))
    );
    assert_eq!(
        observed.watch_invocation.metadata,
        [(sealed_patterns::METADATA_KEY.to_owned(), marked(WATCH_NOTE))].into()
    );
    assert_eq!(answer.status, 200, "{body}");
    for (index, number) in WATCH_ITEMS.into_iter().enumerate() {
        let event = format!(
            "id: {}\nevent: item\ndata: {{\"number\":\"{}\"}}\n\n",
            index + 1,
            marked(number)
        );
        assert!(body.contains(&event), "{event:?} is not in {body}");
    }
    assert!(
        body.contains("event: final\ndata: {\"outcome\":{\"attempts\":1,")
            && body.contains("\"code\":\"OK\",\"detailCode\":\"\",\"executed\":\"YES\""),
        "the request stream does not end OK in {body}"
    );

    assert_eq!(
        observed.chat_invocation.payload,
        Some(item(&marked(CHAT_REQUEST)))
    );
    assert_eq!(observed.chat_invocation.forwarded_token, tokens.chat);
    assert_eq!(
        observed.chat_invocation.metadata,
        [(sealed_patterns::METADATA_KEY.to_owned(), marked(CHAT_NOTE))].into()
    );
    assert_eq!(observed.chat_up, (2, item(&marked(CHAT_UP))));
    assert_eq!(
        observed.chat_down,
        [
            (1, item(&marked(CHAT_DOWN[0]))),
            (2, item(&marked(CHAT_DOWN[1])))
        ]
    );
    assert_eq!(
        observed.chat_done.payload,
        invoice_item(&marked(CHAT_RESULT))
    );

    assert_eq!(
        observed.notice_invocation.payload,
        Some(
            broadcast_contract::pb::Notice {
                notice_id: marked(NOTICE_REQUEST)
            }
            .encode_to_vec()
        )
    );
    assert_eq!(observed.notice_invocation.forwarded_token, tokens.notice);
    assert_eq!(
        observed.notice_invocation.metadata,
        [(
            sealed_patterns::METADATA_KEY.to_owned(),
            marked(NOTICE_NOTE)
        )]
        .into()
    );
    let [branch] = observed.notice_done.branches.as_slice() else {
        return Err(format!(
            "the Broadcast ended with {:?}",
            observed.notice_done.branches
        )
        .into());
    };
    assert_eq!(
        broadcast_contract::pb::Receipt::decode(branch.payload.as_slice())?.number,
        marked(NOTICE_RESULT),
        "the Broadcast delivers the result of its branch intact"
    );
    Ok(())
}

/// A responder of the `warehouse` group that serves the billing and orders contracts of `rig`'s node.
pub(crate) async fn warehouse_of(
    rig: &crate::ui_rig::Rig,
) -> Result<ostrel_e2e::responder_process::ResponderProcess, Box<dyn std::error::Error>> {
    rig.responder("warehouse", false, false).await
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: the client's calls, the node's answers and the audit share one cluster"
)]
async fn an_mcp_client_lists_calls_and_can_neither_read_a_payload_nor_push_a_contract_nor_cancel_with_writes_off()
-> Test {
    use rmcp::ServiceExt as _;
    use rmcp::model::CallToolRequestParams;

    let rig = crate::ui_rig::Rig::start("").await?;
    rig.push_what_the_warehouse_serves(ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET)
        .await?;
    let responder = warehouse_of(&rig).await?;
    let caller = rig.caller().await?;
    let order = Behaviour::Hang.order_id("held-by-mcp");
    let running = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = running.call_id().to_string();
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;
    let url = format!("{}/mcp", rig.node.control_url());
    let operator = rig.bearer("operator").await?;

    let client = ().serve(crate::mcp_client::transport(&url, &operator)).await?;
    let tools = client.list_all_tools().await?;
    let listed = client
        .call_tool(CallToolRequestParams::new("list_calls").with_arguments(
            serde_json::Map::from_iter([("state".to_owned(), json!("NON_TERMINAL"))]),
        ))
        .await?;
    let cancelled = client
        .call_tool(CallToolRequestParams::new("cancel_call").with_arguments(
            serde_json::Map::from_iter([
                ("call_id".to_owned(), json!(call_id)),
                ("reason".to_owned(), json!("an agent tried")),
            ]),
        ))
        .await?;

    let mut by_name = Vec::new();
    for withheld in ["get_call_payload", "push_contract"] {
        by_name.push(
            client
                .call_tool(CallToolRequestParams::new(withheld))
                .await
                .is_err(),
        );
    }
    let recorded = rig.audit_records("mcp.tool_called", 4).await?;
    let mut tried: Vec<(String, String, String)> = recorded
        .iter()
        .map(|record| {
            (
                text_at(record, "/target"),
                text_at(record, "/outcome"),
                text_at(record, "/actor/surface"),
            )
        })
        .collect();
    tried.sort();

    assert_eq!(
        by_name,
        [true, true],
        "a tool that is not offered is a protocol error by name"
    );
    assert_eq!(
        tried,
        [
            ("cancel_call", "denied"),
            ("get_call_payload", "denied"),
            ("list_calls", "accepted"),
            ("push_contract", "denied"),
        ]
        .map(|(tool, outcome)| (tool.to_owned(), outcome.to_owned(), "mcp".to_owned()))
    );
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(
        names.len(),
        11,
        "an operator is offered eleven read tools: {names:?}"
    );
    for withheld in [
        "cancel_call",
        "get_call_payload",
        "get_payload",
        "push_contract",
        "contracts_push",
    ] {
        assert!(!names.contains(&withheld), "{withheld} is offered");
    }
    assert!(
        names
            .iter()
            .all(|name| !name.contains("payload") && !name.contains("push"))
    );
    let items = listed
        .structured_content
        .as_ref()
        .and_then(|content| content.pointer("/items"))
        .and_then(serde_json::Value::as_array)
        .ok_or("list_calls answered no items")?;
    let ids: Vec<&str> = items
        .iter()
        .filter_map(|item| item["callId"].as_str())
        .collect();
    assert_eq!(ids, [call_id.as_str()]);
    assert_eq!(cancelled.is_error, Some(true));
    let said = cancelled
        .content
        .first()
        .and_then(|block| block.as_text())
        .map_or_else(String::new, |text| text.text.clone());
    assert_eq!(
        said,
        "`cancel_call` is not available: `control.mcp.allow_writes` is false"
    );
    let still = reqwest::Client::new()
        .get(format!("{}/api/v1/calls/{call_id}", rig.node.control_url()))
        .bearer_auth(rig.bearer("viewer").await?)
        .send()
        .await?
        .json::<serde_json::Value>()
        .await?;
    assert_eq!(still["state"], json!("RUNNING"), "{still}");
    let refused = reqwest::Client::new()
        .post(&url)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await?;
    assert_eq!(refused.status().as_u16(), 401);
    assert!(
        refused.headers()["www-authenticate"]
            .to_str()?
            .contains("resource_metadata="),
        "{:?}",
        refused.headers()
    );
    drop(running);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario told in the order it happens: its refusals and the audited reveal share one populated cluster"
)]
async fn the_ui_reveal_of_a_payload_is_refused_for_an_op_not_inspectable_and_for_an_operator_and_audited_when_an_admin_sees_one()
-> Test {
    use crate::m7_ui::WAIT;

    let rig = crate::ui_rig::Rig::start("").await?;
    let inspectable = ostrel_e2e::descriptors::Contract::of(
        ostrel_contract_fixtures::billing_contract::DESCRIPTOR_SET,
    )?
    .with_op_options("Invoices", "Issue", |options| {
        options.inspectable = Some(true);
    })?;
    rig.push_what_the_warehouse_serves(&inspectable.descriptor_set)
        .await?;
    let _responder = warehouse_of(&rig).await?;
    let caller = rig.caller().await?;
    let order = "inspected-order";
    let issued = accepted(&caller, issue_call(order, LONG_CALL)?).await?;
    let invoices_id = issued.call_id().to_string();
    let issued_result = issued.result().await;
    let moved = accepted(
        &caller,
        move_call(&Behaviour::Answer, "not-inspectable", LONG_CALL)?,
    )
    .await?;
    let moves_id = moved.call_id().to_string();
    let moved_result = moved.result().await;
    assert_eq!(invoice_of(issued_result)?, invoice_number(order));
    assert!(matches!(moved_result, ostrel_sdk::Completion::Response(_)));
    let reveal = |call: String| {
        let browser = &rig.browser;
        let base = rig.base.clone();
        async move {
            browser.goto(&format!("{base}/ui/calls/{call}")).await?;
            browser
                .until_true(
                    "the reveal offered",
                    WAIT,
                    "return !!document.querySelector('#reveal-out');",
                )
                .await?;
            Ok::<_, Box<dyn std::error::Error>>(())
        }
    };

    rig.sign_in_as("operator").await?;
    reveal(invoices_id.clone()).await?;
    let offered_to_an_operator = rig
        .browser
        .run(
            "const b = document.querySelector('form[hx-post$=\"/payload\"] button'); return b ? b.disabled : null;",
            Vec::new(),
        )
        .await?;
    rig.browser
        .run(
            "const token = JSON.parse(document.querySelector('[hx-headers]').getAttribute('hx-headers'))['X-CSRF-Token']; fetch(location.pathname + '/payload', {method: 'POST', headers: {'X-CSRF-Token': token, 'Content-Type': 'application/x-www-form-urlencoded'}, body: 'part=result'}).then(r => { window.__posted = r.status; }); return true;",
            Vec::new(),
        )
        .await?;
    rig.browser
        .until_true(
            "the operator's forced reveal answered",
            WAIT,
            "return window.__posted !== undefined;",
        )
        .await?;
    let forced = rig
        .browser
        .run("return window.__posted;", Vec::new())
        .await?;
    let denied = rig.audit_records("control.denied", 1).await?;
    rig.sign_in_as("admin").await?;
    reveal(moves_id.clone()).await?;
    rig.browser
        .click("form[hx-post$=\"/payload\"] button")
        .await?;
    rig.browser
        .until_true(
            "the refusal shown in place",
            WAIT,
            "return document.querySelector('#reveal-out').textContent.trim().length > 0;",
        )
        .await?;
    let refused = rig.browser.text("#reveal-out").await?.unwrap_or_default();
    reveal(invoices_id.clone()).await?;
    rig.browser
        .click("form[hx-post$=\"/payload\"] button")
        .await?;
    rig.browser
        .until_true(
            "the payload shown in place",
            WAIT,
            "return document.querySelector('#reveal-out').textContent.includes('number');",
        )
        .await?;
    let shown = rig.browser.text("#reveal-out").await?.unwrap_or_default();
    let audited = rig.audit_records("payload.viewed", 2).await?;

    assert_eq!(
        offered_to_an_operator,
        json!(true),
        "an operator's Reveal button is disabled"
    );
    assert_eq!(
        forced,
        json!(403),
        "the server refuses an operator's reveal whatever the button says"
    );
    assert!(
        denied
            .iter()
            .any(|record| text_at(record, "/actor/subject") == "olga"
                && text_at(record, "/actor/surface") == "ui"
                && text_at(record, "/details/detail").contains("needs the `admin` role")),
        "the refusal is audited as a denial of olga: {denied:?}"
    );
    assert!(shown.contains(&invoice_number(order)), "{shown}");
    assert!(!refused.contains("number"), "{refused}");
    assert!(refused.to_lowercase().contains("inspect"), "{refused}");
    let mut records: Vec<(String, String, String, String, String)> = audited
        .iter()
        .map(|record| {
            (
                text_at(record, "/target"),
                text_at(record, "/outcome"),
                text_at(record, "/details/part"),
                text_at(record, "/actor/subject"),
                text_at(record, "/actor/surface"),
            )
        })
        .collect();
    records.sort();
    let mut expected = vec![
        (moves_id, "denied", "result", "root", "ui"),
        (invoices_id, "accepted", "result", "root", "ui"),
    ]
    .into_iter()
    .map(|(a, b, c, d, e)| (a, b.to_owned(), c.to_owned(), d.to_owned(), e.to_owned()))
    .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(records, expected);
    Ok(())
}
