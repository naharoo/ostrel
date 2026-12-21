use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;

use ostrel_backend::Clock as _;
use ostrel_backend::types::NewCall;
use ostrel_crypto::{ProviderError, Purpose};
use ostrel_gateway_proto::ostrel::gateway::v1::TraceContext;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::{
    CallMetadata, ForwardBlob, TraceUserAttribute, TraceUserAttributes,
};
use prost::Message as _;

use crate::admission::mod_test::{
    Fixture, keyed_fixture, pipeline, sealed_fixture, stamped, start,
};
use crate::admission::*;
use crate::payload_seal::{Place, SealFailure};
use crate::span_id_draw::SpanIdDraw;
use crate::spans::{RecordingSpans, SampleRatio, SpanDetail};
use crate::test_backend::FakeCall;
use crate::test_seal::{SealRig, seal_rig};
use crate::test_support::{access_token, system_time};

const SAMPLED_TRACE: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

pub(super) fn sampled(fixture: &mut Fixture) {
    fixture.request.trace = TraceContext {
        traceparent: SAMPLED_TRACE.to_owned(),
        ..TraceContext::default()
    };
}

fn listing_the_subject() -> AdmitSpans {
    AdmitSpans::new(
        Arc::new(RecordingSpans::default()),
        SpanDetail {
            include_tenant: false,
            user_attributes: vec!["subject".to_owned()],
        },
        SampleRatio::try_from(0.0).expect("a ratio"),
    )
}

pub(super) async fn admitted_under(fixture: &Fixture, rig: Option<&SealRig>) -> NewCall {
    let mut pipeline = pipeline(fixture)
        .describing_admissions_by(listing_the_subject())
        .drawing_span_ids_by(SpanIdDraw::RANDOM);
    if let Some(rig) = rig {
        pipeline = pipeline.sealing_by(Arc::clone(&rig.seal));
    }
    pipeline
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");
    let mut stored = fixture.backend.admitted();
    assert_eq!(stored.len(), 1, "one call was written");
    stored.remove(0).0
}

fn place(call: &NewCall, purpose: Purpose) -> Place<'_> {
    Place {
        call_id: &call.record.call_id,
        op_id: &call.record.op_id,
        tenant: &call.record.tenant,
        purpose,
        seq: 0,
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn subject_attribute(attributes: &TraceUserAttributes) -> &TraceUserAttribute {
    assert_eq!(attributes.entries.len(), 1, "{attributes:?}");
    &attributes.entries[0]
}

#[tokio::test]
async fn an_op_that_encrypts_stores_its_request_forward_blob_token_and_user_attributes_as_envelopes()
 {
    let mut fixture = sealed_fixture("SealedForwarding", stamped()).await;
    sampled(&mut fixture);
    let token = fixture.request.user_token.clone().expect("a user token");
    let rig = seal_rig();

    let call = admitted_under(&fixture, Some(&rig)).await;

    let stored_token = call.forwarded_token.as_ref().expect("a token").expose();
    assert!(!contains(&call.record.request, b"A-1"), "the request");
    assert!(
        !contains(&call.record.forward, b"orders-app"),
        "the forward blob"
    );
    assert!(
        !contains(stored_token, token.as_bytes()),
        "the token is not the raw token"
    );
    assert_eq!(
        call.record.trace_user_attributes, None,
        "no plaintext attributes"
    );
    assert!(
        !call.record.sealed_trace_user_attributes.is_empty(),
        "the attributes are kept sealed"
    );

    let request = rig
        .seal
        .open(
            true,
            &place(&call, Purpose::Request),
            call.record.request.clone().into(),
        )
        .await
        .expect("the request opens");
    assert_eq!(request.as_ref(), stamped().as_slice());
    let forward = rig
        .seal
        .open(
            true,
            &place(&call, Purpose::Forward),
            call.record.forward.clone().into(),
        )
        .await
        .expect("the forward blob opens");
    let blob = ForwardBlob::decode(forward).expect("a forward blob");
    assert_eq!(blob.client.expect("a client").id, "orders-app");
    let opened_token = rig
        .seal
        .open(true, &place(&call, Purpose::Token), stored_token.clone())
        .await
        .expect("the token opens");
    assert_eq!(opened_token.as_ref(), token.as_bytes());
    let attributes = rig
        .seal
        .open(
            true,
            &place(&call, Purpose::UserAttributes),
            call.record.sealed_trace_user_attributes.clone().into(),
        )
        .await
        .expect("the attributes open");
    let attributes = TraceUserAttributes::decode(attributes).expect("attributes");
    assert_eq!(subject_attribute(&attributes).name, "subject");
}

#[tokio::test]
async fn without_a_provider_the_bytes_stored_are_the_plaintext() {
    let mut fixture = keyed_fixture("Forwarding", stamped()).await;
    fixture.user_auth = crate::test_support::user_auth();
    fixture.request.user_token = Some(access_token("orders-app", system_time(start())));
    sampled(&mut fixture);
    let token = fixture.request.user_token.clone().expect("a user token");

    let call = admitted_under(&fixture, None).await;

    assert_eq!(call.record.request, stamped());
    let blob = ForwardBlob::decode(call.record.forward.as_slice()).expect("a plain forward blob");
    assert_eq!(blob.client.expect("a client").id, "orders-app");
    assert_eq!(
        call.forwarded_token.expect("a token").expose().as_ref(),
        token.as_bytes()
    );
    assert_eq!(call.record.sealed_trace_user_attributes, Vec::<u8>::new());
    let attributes = call.record.trace_user_attributes.expect("plain attributes");
    assert_eq!(subject_attribute(&attributes).name, "subject");
}

#[tokio::test]
async fn an_op_that_does_not_encrypt_keeps_its_payloads_in_the_clear_and_still_seals_the_token_under_a_provider()
 {
    let mut fixture = sealed_fixture("Forwarding", stamped()).await;
    sampled(&mut fixture);
    let token = fixture.request.user_token.clone().expect("a user token");
    let rig = seal_rig();

    let call = admitted_under(&fixture, Some(&rig)).await;

    assert_eq!(call.record.request, stamped());
    assert!(ForwardBlob::decode(call.record.forward.as_slice()).is_ok());
    assert!(call.record.trace_user_attributes.is_some());
    assert_eq!(call.record.sealed_trace_user_attributes, Vec::<u8>::new());
    let stored = call.forwarded_token.as_ref().expect("a token").expose();
    assert_ne!(stored.as_ref(), token.as_bytes(), "the token is sealed");
    let opened = rig
        .seal
        .open(false, &place(&call, Purpose::Token), stored.clone())
        .await
        .expect("the token opens");
    assert_eq!(opened.as_ref(), token.as_bytes());
}

#[tokio::test]
async fn an_op_that_forwards_no_token_stores_none_with_encryption_on() {
    let mut fixture = sealed_fixture("Sealed", stamped()).await;
    sampled(&mut fixture);
    let rig = seal_rig();

    let call = admitted_under(&fixture, Some(&rig)).await;

    assert_eq!(call.forwarded_token, None);
    assert!(!contains(&call.record.request, b"A-1"));
}

#[tokio::test]
async fn a_sealed_field_opens_only_under_its_own_purpose_and_call() {
    let mut fixture = sealed_fixture("SealedForwarding", stamped()).await;
    sampled(&mut fixture);
    let rig = seal_rig();
    let call = admitted_under(&fixture, Some(&rig)).await;
    let request: Bytes = call.record.request.clone().into();

    let as_forward = rig
        .seal
        .open(true, &place(&call, Purpose::Forward), request.clone())
        .await
        .expect_err("a request is no forward blob");
    let mut other = place(&call, Purpose::Request);
    other.call_id = "c_other";
    let elsewhere = rig
        .seal
        .open(true, &other, request)
        .await
        .expect_err("a request of another call");

    assert!(
        matches!(as_forward, SealFailure::Corrupt(_)),
        "{as_forward:?}"
    );
    assert!(
        matches!(elsewhere, SealFailure::Corrupt(_)),
        "{elsewhere:?}"
    );
}

fn unavailable() -> ProviderError {
    ProviderError::Unavailable {
        reason: "no route".to_owned(),
    }
}

fn key_unavailable() -> Outcome {
    Outcome {
        code: OutcomeCode::Internal.into(),
        executed: Executed::No.into(),
        detail: "the key for the call's payloads is unavailable".to_owned(),
        detail_code: "KEY_UNAVAILABLE".to_owned(),
        ..Outcome::default()
    }
}

fn admit_calls_sent(fixture: &Fixture) -> Vec<NewCall> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            let FakeCall::Admit(call) = call else {
                return None;
            };
            Some(call)
        })
        .collect()
}

fn within(fixture: &mut Fixture, timeout: Duration) {
    fixture.request.options.timeout = Some(prost_types::Duration::try_from(timeout).expect("fits"));
}

async fn refused_by(fixture: &Fixture, rig: &SealRig) -> Outcome {
    pipeline(fixture)
        .sealing_by(Arc::clone(&rig.seal))
        .admit(fixture.request.clone())
        .await
        .expect_err("the call is refused")
        .outcome()
}

#[tokio::test(start_paused = true)]
async fn a_dek_the_provider_refuses_refuses_the_call_key_unavailable_and_writes_nothing() {
    let fixture = sealed_fixture("Sealed", stamped()).await;
    let rig = seal_rig();
    rig.provider.fail_next([ProviderError::Refused {
        reason: "key disabled".to_owned(),
    }]);

    let outcome = refused_by(&fixture, &rig).await;

    assert_eq!(outcome, key_unavailable());
    assert_eq!(rig.provider.asked(), 1, "a refusal is not asked again");
    assert_eq!(
        admit_calls_sent(&fixture),
        Vec::new(),
        "no admission was sent"
    );
    assert_eq!(fixture.backend.admitted(), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_dek_the_provider_could_not_give_at_first_is_asked_again_and_the_call_is_admitted() {
    let fixture = sealed_fixture("Sealed", stamped()).await;
    let rig = seal_rig();
    rig.provider.fail_next([unavailable(), unavailable()]);
    let started = fixture.local.now();

    pipeline(&fixture)
        .sealing_by(Arc::clone(&rig.seal))
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(rig.provider.asked(), 3);
    assert_eq!(fixture.backend.admitted().len(), 1);
    let spent = fixture.local.now().unix_micros() - started.unix_micros();
    assert_eq!(spent, 100_000, "two waits of the backoff floor");
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_stays_unavailable_is_asked_until_a_wait_would_leave_under_a_try_floor_of_the_deadline()
 {
    for (timeout, asked) in [(1000, 19), (999, 18)] {
        let mut fixture = sealed_fixture("Sealed", stamped()).await;
        within(&mut fixture, Duration::from_millis(timeout));
        let rig = seal_rig();
        rig.provider.fail_next(vec![unavailable(); 100]);

        let outcome = refused_by(&fixture, &rig).await;

        assert_eq!(outcome, key_unavailable(), "{timeout} ms");
        assert_eq!(rig.provider.asked(), asked, "{timeout} ms");
        assert_eq!(fixture.backend.admitted(), Vec::new(), "{timeout} ms");
    }
}

#[tokio::test(start_paused = true)]
async fn an_admission_that_is_tried_again_sends_the_one_call_it_sealed() {
    let fixture = sealed_fixture("SealedForwarding", stamped()).await;
    let rig = seal_rig();
    fixture
        .backend
        .script_admits([crate::test_backend::AdmitReply::NotExecuted]);

    pipeline(&fixture)
        .sealing_by(Arc::clone(&rig.seal))
        .admit(fixture.request.clone())
        .await
        .expect("the second try admits the call");

    let sent = admit_calls_sent(&fixture);
    assert_eq!(sent.len(), 2, "two tries");
    assert_eq!(sent[0], sent[1], "the same sealed call, never sealed again");
    assert_eq!(rig.provider.asked(), 1);
}

pub(super) fn with_metadata(fixture: &mut Fixture) {
    fixture
        .request
        .metadata
        .insert("x-acme-region".to_owned(), "eu-west".to_owned());
}

#[tokio::test]
async fn the_custom_metadata_of_an_op_that_encrypts_is_stored_as_an_envelope_that_opens_under_its_purpose()
 {
    let mut fixture = sealed_fixture("SealedForwarding", stamped()).await;
    with_metadata(&mut fixture);
    let rig = seal_rig();

    let call = admitted_under(&fixture, Some(&rig)).await;

    assert!(
        !contains(&call.record.metadata, b"eu-west"),
        "the value is kept in the clear"
    );
    assert!(
        !contains(&call.record.metadata, b"x-acme-region"),
        "the key is kept in the clear"
    );
    let opened = rig
        .seal
        .open(
            true,
            &place(&call, Purpose::Metadata),
            call.record.metadata.clone().into(),
        )
        .await
        .expect("the metadata opens");
    let metadata = CallMetadata::decode(opened).expect("call metadata");
    assert_eq!(
        metadata.entries.get("x-acme-region").map(String::as_str),
        Some("eu-west")
    );
    let elsewhere = rig
        .seal
        .open(
            true,
            &place(&call, Purpose::Forward),
            call.record.metadata.clone().into(),
        )
        .await
        .expect_err("metadata is no forward blob");
    assert!(
        matches!(elsewhere, SealFailure::Corrupt(_)),
        "{elsewhere:?}"
    );
}

#[tokio::test]
async fn the_custom_metadata_of_an_op_that_does_not_encrypt_stays_in_the_clear() {
    let mut fixture = sealed_fixture("Forwarding", stamped()).await;
    with_metadata(&mut fixture);
    let rig = seal_rig();

    let call = admitted_under(&fixture, Some(&rig)).await;

    assert!(contains(&call.record.metadata, b"eu-west"));
}
