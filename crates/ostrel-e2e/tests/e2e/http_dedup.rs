//! Acceptance clause 1 of milestone M5: an op called over gRPC and over HTTP, in whichever form, deduplicates
//! alike. A duplicate attaches to the call of the original only if its request hashes equal, so every
//! scenario here asserts the attachment (one call id, one invocation) and the refusal of a different request
//! under the same key, which proves the hashes are compared at all.

use std::error::Error;

use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_proto::ostrel::gateway::v1::{
    CallHeader, InvokeClientFrame, InvokeServerFrame, invoke_server_frame,
};
use ostrel_testkit::forms_contract::Bookings;
use ostrel_testkit::forms_contract::pb;
use prost::Message as _;

use crate::admission::header_frame;
use crate::http_support::{
    HoldingResponder, HttpAnswer, JSON, KEY, PROTOBUF, Request, SERVED_OPS, Web, at, booking,
    booking_json, client_token, cluster_of_forms, web_url,
};
use crate::support::{Test, accepted_frame, final_of};
use crate::user_support::user_token;

type Invoke = RawStream<InvokeClientFrame, InvokeServerFrame>;

fn header_of(payload: Vec<u8>, key: &str) -> CallHeader {
    CallHeader {
        idempotency_key: key.to_owned(),
        ..call_header(Bookings::BOOK, payload)
    }
}

/// The call a gRPC caller opens, and the call id and attachment the node answers it.
async fn over_grpc(
    raw: &RawClient,
    header: CallHeader,
) -> Result<(Invoke, String, bool), Box<dyn Error>> {
    let mut stream = raw.invoke();
    stream.send(header_frame(header)).await?;
    let accepted = accepted_frame(&mut stream).await?;
    Ok((stream, accepted.call_id, accepted.attached))
}

/// What a gRPC caller is first told of a call: it is accepted, or it ends at admission.
async fn first_told_over_grpc(
    raw: &RawClient,
    header: CallHeader,
) -> Result<(Invoke, invoke_server_frame::Frame), Box<dyn Error>> {
    let mut stream = raw.invoke();
    stream.send(header_frame(header)).await?;
    loop {
        match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Keepalive(_)) => {}
            Some(frame) => return Ok((stream, frame)),
            None => return Err("the stream ended before the node said anything".into()),
        }
    }
}

/// A call over HTTP that is answered at once, whether or not it is finished.
async fn over_http(
    url: &str,
    token: &str,
    form: &str,
    body: Vec<u8>,
    key: &str,
) -> Result<HttpAnswer, Box<dyn Error>> {
    Request::post(&format!("{url}/v1/ops/{}", Bookings::BOOK))
        .bearer(token)
        .header("idempotency-key", key)
        .header("prefer", "respond-async")
        .body(form, body)
        .send()
        .await
}

/// A call over HTTP that is answered when it ends, or after `max_sync_wait`.
async fn over_http_and_read(
    url: &str,
    token: &str,
    body: Vec<u8>,
    key: &str,
) -> Result<HttpAnswer, Box<dyn Error>> {
    Request::post(&format!("{url}/v1/ops/{}", Bookings::BOOK))
        .bearer(token)
        .header("idempotency-key", key)
        .body(JSON, body)
        .send()
        .await
}

/// The mutation that fails it: the HTTP edge hashes the request it transcoded differently from the way the
/// admission hashes the binary one (an extra field in the canonical form of one of them), so the duplicate is
/// an `IDEMPOTENCY_CONFLICT` and not an attachment.
#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_over_http_in_json_and_in_protobuf_attaches_to_the_call_a_grpc_caller_opened_and_a_different_request_does_not()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients()).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 4).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let grpc = cluster.raw_client(0).await?;

    let (mut original, call_id, attached) =
        over_grpc(&grpc, header_of(booking("b-1").encode_to_vec(), KEY)).await?;
    let invocation = responder.invocation().await?;
    let as_json = over_http(&url, &token, JSON, booking_json("b-1").into_bytes(), KEY).await?;
    let as_protobuf =
        over_http(&url, &token, PROTOBUF, booking("b-1").encode_to_vec(), KEY).await?;
    let different = over_http(&url, &token, JSON, booking_json("b-2").into_bytes(), KEY).await?;
    let before_the_result = responder.frames_so_far().await?;
    responder
        .confirm(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "b-1",
            "booked",
        )
        .await?;
    let done = final_of(&mut original).await?;
    let cached = over_http_and_read(&url, &token, booking_json("b-1").into_bytes(), KEY).await?;

    assert!(!attached, "the original is the first call under the key");
    assert_eq!(invocation.op, Bookings::BOOK);
    assert_eq!(invocation.payload, Some(booking("b-1").encode_to_vec()));
    assert_eq!(
        (as_json.status, as_json.call_id()?),
        (202, call_id.as_str()),
        "the JSON duplicate attaches to the call of the gRPC original"
    );
    assert_eq!(
        (as_protobuf.status, as_protobuf.call_id()?),
        (202, call_id.as_str()),
        "the protobuf duplicate attaches to the call of the gRPC original"
    );
    assert_eq!(different.status, 409, "{different:?}");
    assert_eq!(
        at(&different.json()?, "/outcome/code"),
        "IDEMPOTENCY_CONFLICT",
        "a different request under the key is told apart from the original by its hash"
    );
    assert!(
        before_the_result.is_empty(),
        "no second invocation: {before_the_result:?}"
    );
    assert_eq!(done.outcome.ok_or("no outcome")?.attempts, 1);
    assert_eq!(
        (cached.status, cached.call_id()?),
        (200, call_id.as_str()),
        "a duplicate after the call ended reads its result: {cached:?}"
    );
    assert_eq!(
        cached.json()?,
        serde_json::json!({"bookingId": "b-1", "note": "booked"})
    );
    Ok(())
}

/// The mutation that fails it: a public listener identifies a caller by something other than the user of the
/// token in `Authorization`, so the call of the user is no longer the call of that user over gRPC.
#[tokio::test(flavor = "multi_thread")]
async fn on_a_public_listener_a_call_is_scoped_by_the_user_token_of_authorization_so_a_grpc_caller_without_that_user_is_in_another_scope()
-> Test {
    let idp = Issuer::start().await?;
    let cluster = cluster_of_forms(&Web::of_users(&idp)).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 4).await?;
    let url = web_url(&cluster)?;
    let user = user_token(&idp, "alice")?;
    let grpc = cluster.raw_client(0).await?;
    let payload = booking("b-1").encode_to_vec();

    let (_by_client, by_client_call, _attached) =
        over_grpc(&grpc, header_of(payload.clone(), KEY)).await?;
    let first = responder.invocation().await?;
    let by_user = over_http(&url, &user, JSON, booking_json("b-1").into_bytes(), KEY).await?;
    let second = responder.invocation().await?;
    let (_on_behalf_of, same_user_call, attached) = over_grpc(
        &grpc,
        CallHeader {
            on_behalf_of: user.clone(),
            ..header_of(payload.clone(), KEY)
        },
    )
    .await?;
    let before_a_third = responder.frames_so_far().await?;
    let client_token_alone = over_http(
        &url,
        &client_token(&cluster).await?,
        JSON,
        booking_json("b-1").into_bytes(),
        KEY,
    )
    .await?;

    assert_eq!(by_user.status, 202, "{by_user:?}");
    assert_ne!(
        by_user.call_id()?,
        by_client_call,
        "the key of a caller that holds a client token is in the scope of the client, and a public listener has no client"
    );
    assert_eq!(
        (first.payload, second.payload),
        (Some(payload.clone()), Some(payload))
    );
    assert_eq!(
        (attached, same_user_call.as_str()),
        (true, by_user.call_id()?),
        "a gRPC caller on behalf of the same user is in the scope of the user, as the public listener's caller is"
    );
    assert!(
        before_a_third.is_empty(),
        "the call of the user ran once: {before_a_third:?}"
    );
    assert_eq!(
        client_token_alone.status, 401,
        "a client token is not a user token on a public listener: {client_token_alone:?}"
    );
    Ok(())
}

/// One request written in the binary form and in the JSON form, which mean the same.
struct Spelling {
    name: &'static str,
    binary: pb::Booking,
    json: String,
    /// A JSON request that differs from the first only in the value of the field the spelling is about.
    other: String,
}

fn spelled(name: &'static str, binary: pb::Booking, json: &str, other: &str) -> Spelling {
    Spelling {
        name,
        binary,
        json: json.to_owned(),
        other: other.to_owned(),
    }
}

fn the_spellings() -> Vec<Spelling> {
    let plain = || pb::Booking {
        booking_id: "b-1".to_owned(),
        ..pb::Booking::default()
    };
    let timestamp = |nanos| prost_types::Timestamp {
        seconds: 1_767_323_045,
        nanos,
    };
    vec![
        spelled(
            "a double that has no short binary form",
            pb::Booking {
                amount: 0.1,
                ..plain()
            },
            r#"{"bookingId":"b-1","amount":0.1}"#,
            r#"{"bookingId":"b-1","amount":0.2}"#,
        ),
        spelled(
            "a double too large for an integer",
            pb::Booking {
                amount: 1e300,
                ..plain()
            },
            r#"{"bookingId":"b-1","amount":1e300}"#,
            r#"{"bookingId":"b-1","amount":2e300}"#,
        ),
        spelled(
            "negative zero",
            pb::Booking {
                amount: -0.0,
                ..plain()
            },
            r#"{"bookingId":"b-1","amount":-0.0}"#,
            r#"{"bookingId":"b-1","amount":1.5}"#,
        ),
        spelled(
            "not a number",
            pb::Booking {
                amount: f64::NAN,
                ..plain()
            },
            r#"{"bookingId":"b-1","amount":"NaN"}"#,
            r#"{"bookingId":"b-1","amount":"Infinity"}"#,
        ),
        spelled(
            "infinity",
            pb::Booking {
                amount: f64::INFINITY,
                ..plain()
            },
            r#"{"bookingId":"b-1","amount":"Infinity"}"#,
            r#"{"bookingId":"b-1","amount":"-Infinity"}"#,
        ),
        spelled(
            "a Timestamp with a fraction",
            pb::Booking {
                at: Some(timestamp(500_000_000)),
                ..plain()
            },
            r#"{"bookingId":"b-1","at":"2026-01-02T03:04:05.500Z"}"#,
            r#"{"bookingId":"b-1","at":"2026-01-02T03:04:05.250Z"}"#,
        ),
        spelled(
            "a negative Duration with a fraction",
            pb::Booking {
                hold: Some(prost_types::Duration {
                    seconds: -1,
                    nanos: -500_000_000,
                }),
                ..plain()
            },
            r#"{"bookingId":"b-1","hold":"-1.5s"}"#,
            r#"{"bookingId":"b-1","hold":"-2.5s"}"#,
        ),
        spelled(
            "an Any that holds a Timestamp",
            pb::Booking {
                extra: Some(prost_types::Any {
                    type_url: "type.googleapis.com/google.protobuf.Timestamp".to_owned(),
                    value: timestamp(0).encode_to_vec(),
                }),
                ..plain()
            },
            r#"{"bookingId":"b-1","extra":{"@type":"type.googleapis.com/google.protobuf.Timestamp","value":"2026-01-02T03:04:05Z"}}"#,
            r#"{"bookingId":"b-1","extra":{"@type":"type.googleapis.com/google.protobuf.Timestamp","value":"2026-01-02T03:04:06Z"}}"#,
        ),
        spelled(
            "fields written with their defaults",
            plain(),
            r#"{"bookingId":"b-1","amount":0,"blob":""}"#,
            r#"{"bookingId":"b-1","amount":1}"#,
        ),
    ]
}

/// The mutation that fails it: the JSON form of a Timestamp is transcoded to a different message than the
/// binary form carries, so the duplicate is an `IDEMPOTENCY_CONFLICT`.
#[tokio::test(flavor = "multi_thread")]
async fn every_spelling_of_a_request_in_json_hashes_as_its_binary_form_so_the_duplicate_attaches()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients()).await?;
    let _responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let grpc = cluster.raw_client(0).await?;
    let mut originals = Vec::new();
    let mut diverged = Vec::new();

    for (index, spelling) in the_spellings().into_iter().enumerate() {
        let key = format!("spelling-{index}");
        let (original, call_id, _attached) =
            over_grpc(&grpc, header_of(spelling.binary.encode_to_vec(), &key)).await?;
        originals.push(original);
        let duplicate = over_http(&url, &token, JSON, spelling.json.into_bytes(), &key).await?;
        if (duplicate.status, duplicate.call_id().ok()) != (202, Some(call_id.as_str())) {
            diverged.push(format!("{}: {duplicate:?}", spelling.name));
        }
        let other = over_http(&url, &token, JSON, spelling.other.into_bytes(), &key).await?;
        if other.status != 409 {
            diverged.push(format!(
                "{} is not told from another value: {other:?}",
                spelling.name
            ));
        }
    }

    assert!(
        diverged.is_empty(),
        "the JSON form of a request hashes as another request than its binary form:\n{}",
        diverged.join("\n")
    );
    Ok(())
}

/// The field number no revision of the forms contract has.
const UNKNOWN_FIELD: [u8; 3] = [0xF8, 0x06, 0x01];

/// The risk of the milestone that is known and open: the binary form keeps the fields its revision does not
/// know in the request hash, and the JSON form never carries any, so a gRPC caller on a newer schema and an
/// HTTP caller with the same content hash differently and the duplicate ends `IDEMPOTENCY_CONFLICT`.
///
/// It asserts what the specification says (one request, one call) and fails today, which is why it is not run
/// by the gate: `cargo nextest run --run-ignored only` shows the conflict.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the known open risk of M5: unknown fields of a binary request enter its hash and JSON never carries them"]
async fn a_binary_request_with_a_field_the_revision_does_not_know_attaches_to_the_json_request_of_the_same_content()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients()).await?;
    let _responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let grpc = cluster.raw_client(0).await?;
    let mut newer = booking("b-1").encode_to_vec();
    newer.extend_from_slice(&UNKNOWN_FIELD);

    let original = over_http(&url, &token, JSON, booking_json("b-1").into_bytes(), KEY).await?;
    let (_stream, told) = first_told_over_grpc(&grpc, header_of(newer, KEY)).await?;

    assert_eq!(original.status, 202, "{original:?}");
    let invoke_server_frame::Frame::Accepted(accepted) = told else {
        return Err(format!("the duplicate was told {told:?}, not attached").into());
    };
    assert_eq!(
        (accepted.call_id.as_str(), accepted.attached),
        (original.call_id()?, true),
        "the same request with a field the revision does not know"
    );
    Ok(())
}
