use std::num::NonZeroU64;
use std::sync::Arc;

use bytes::Bytes;
use ostrel_backend::types::{
    ForwardedToken, Next, Resolve, ResolveReason, ResolveTarget, RevisionNumber, SpanId,
};
use ostrel_crypto::Purpose;
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode, TraceContext};

use super::mod_test::{fixture, sessions_sealing};
use super::*;
use crate::payload_seal::Place;
use crate::test_backend::FakeCall;
use crate::test_seal::{SealRig, seal_rig};
use crate::test_support::{backend_clock, op};

const REQUEST: &[u8] = b"the request marker";
const FORWARD: &[u8] = b"the forward marker";
const TOKEN: &[u8] = b"the token marker";
const OP: &str = "acme.orders.v1.Orders/Create";

fn place(call_id: &CallId, purpose: Purpose) -> Place<'static> {
    let call_id: &'static str = Box::leak(call_id.to_string().into_boxed_str());
    Place {
        call_id,
        op_id: OP,
        tenant: "",
        purpose,
        seq: 0,
    }
}

async fn sealed(rig: &SealRig, call_id: &CallId, purpose: Purpose, plain: &[u8]) -> Bytes {
    rig.seal
        .seal(
            true,
            &place(call_id, purpose),
            Bytes::copy_from_slice(plain),
        )
        .await
        .expect("the field seals")
}

fn claimed(call_id: CallId, pattern: ExchangePattern, encrypt_payloads: bool) -> Invocation {
    let now: Ts = backend_clock().now();
    Invocation {
        forwarded_token: None,
        attempt_ref: AttemptRef {
            call_id,
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        },
        op: op(OP),
        revision: RevisionNumber::try_from(1).expect("a revision number"),
        attempt_span_id: SpanId::from_nonzero(NonZeroU64::MIN),
        exchange_pattern: pattern,
        deadline: now,
        idempotency_key: None,
        payload: Bytes::new(),
        metadata: Bytes::from_static(b"the metadata is stage three's"),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: now,
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline: None,
        encrypt_payloads,
    }
}

async fn sealed_invocation(rig: &SealRig, encrypt_payloads: bool) -> Invocation {
    let call_id = CallId::generate();
    let mut claimed = claimed(call_id, ExchangePattern::RequestResponse, encrypt_payloads);
    if encrypt_payloads {
        claimed.payload = sealed(rig, &call_id, Purpose::Request, REQUEST).await;
        claimed.forward = sealed(rig, &call_id, Purpose::Forward, FORWARD).await;
    } else {
        claimed.payload = Bytes::from_static(REQUEST);
        claimed.forward = Bytes::from_static(FORWARD);
    }
    claimed.forwarded_token = Some(ForwardedToken::new(
        sealed(rig, &call_id, Purpose::Token, TOKEN).await,
    ));
    claimed
}

fn resolved(fixture: &super::mod_test::Fixture) -> Vec<Resolve> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            FakeCall::Resolve(resolve) => Some(resolve),
            _ => None,
        })
        .collect()
}

fn ended(call_id: CallId, detail: &str, detail_code: &str) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::Internal.into(),
                detail: detail.to_owned(),
                detail_code: detail_code.to_owned(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

#[tokio::test]
async fn an_invocation_of_an_op_that_encrypts_is_opened_for_the_responder() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let claimed = sealed_invocation(&rig, true).await;
    let metadata = claimed.metadata.clone();

    let opened = sessions_sealing(&fixture, Arc::clone(&rig.seal), |sessions| async move {
        sessions.open_claimed(claimed).await
    })
    .await
    .expect("the invocation opens");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(opened.forward.as_ref(), FORWARD);
    assert_eq!(
        opened.forwarded_token.expect("a token").expose().as_ref(),
        TOKEN
    );
    assert_eq!(opened.metadata, metadata, "metadata is not sealed yet");
    assert_eq!(resolved(&fixture), Vec::new());
}

#[tokio::test]
async fn an_invocation_of_an_op_that_does_not_encrypt_has_only_its_token_opened() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let claimed = sealed_invocation(&rig, false).await;

    let opened = sessions_sealing(&fixture, Arc::clone(&rig.seal), |sessions| async move {
        sessions.open_claimed(claimed).await
    })
    .await
    .expect("the invocation opens");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(opened.forward.as_ref(), FORWARD);
    assert_eq!(
        opened.forwarded_token.expect("a token").expose().as_ref(),
        TOKEN
    );
}

#[tokio::test]
async fn without_a_provider_an_invocation_is_delivered_as_claimed() {
    let fixture = fixture().await;
    let mut claimed = claimed(CallId::generate(), ExchangePattern::RequestResponse, false);
    claimed.payload = Bytes::from_static(REQUEST);
    claimed.forward = Bytes::from_static(FORWARD);
    claimed.forwarded_token = Some(ForwardedToken::new(Bytes::from_static(TOKEN)));
    let expected = claimed.clone();

    let opened = sessions_sealing(
        &fixture,
        Arc::new(PayloadSeal::disabled()),
        |sessions| async move { sessions.open_claimed(claimed).await },
    )
    .await
    .expect("nothing to open");

    assert_eq!(opened, expected);
}

#[tokio::test]
async fn the_payload_of_a_streaming_call_is_left_as_claimed() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let mut claimed = claimed(CallId::generate(), ExchangePattern::Channel, true);
    claimed.payload = Bytes::from_static(b"a stream item");
    claimed.forward = sealed(
        &rig,
        &claimed.attempt_ref.call_id,
        Purpose::Forward,
        FORWARD,
    )
    .await;

    let opened = sessions_sealing(&fixture, Arc::clone(&rig.seal), |sessions| async move {
        sessions.open_claimed(claimed).await
    })
    .await
    .expect("the invocation opens");

    assert_eq!(opened.payload.as_ref(), b"a stream item");
    assert_eq!(opened.forward.as_ref(), FORWARD);
}

#[tokio::test]
async fn a_payload_whose_key_cannot_be_had_ends_the_call_key_unavailable_through_resolve() {
    let fixture = fixture().await;
    let claimed = sealed_invocation(&seal_rig(), true).await;
    let call_id = claimed.attempt_ref.call_id;
    let strangers = seal_rig();

    let refused = sessions_sealing(
        &fixture,
        Arc::clone(&strangers.seal),
        |sessions| async move { sessions.open_claimed(claimed).await },
    )
    .await
    .expect_err("the key is not held here");

    assert_eq!(refused, Undeliverable::KeyUnavailable);
    assert_eq!(
        resolved(&fixture),
        [ended(
            call_id,
            "the key for the call's payloads is unavailable",
            "KEY_UNAVAILABLE"
        )]
    );
}

#[tokio::test]
async fn a_payload_that_is_no_envelope_ends_the_call_payload_corrupt_through_resolve() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let mut claimed = sealed_invocation(&rig, true).await;
    claimed.payload = Bytes::from_static(REQUEST);
    let call_id = claimed.attempt_ref.call_id;

    let refused = sessions_sealing(&fixture, Arc::clone(&rig.seal), |sessions| async move {
        sessions.open_claimed(claimed).await
    })
    .await
    .expect_err("plain bytes are no envelope");

    assert_eq!(refused, Undeliverable::Corrupt);
    assert_eq!(
        resolved(&fixture),
        [ended(
            call_id,
            "a payload of the call is not a valid envelope",
            "PAYLOAD_CORRUPT"
        )]
    );
}

#[tokio::test]
async fn an_envelope_sealed_for_another_call_is_corrupt_for_this_one() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let mut claimed = sealed_invocation(&rig, true).await;
    claimed.forward = sealed(&rig, &CallId::generate(), Purpose::Forward, FORWARD).await;
    let call_id = claimed.attempt_ref.call_id;

    let refused = sessions_sealing(&fixture, Arc::clone(&rig.seal), |sessions| async move {
        sessions.open_claimed(claimed).await
    })
    .await
    .expect_err("the forward blob belongs to another call");

    assert_eq!(refused, Undeliverable::Corrupt);
    assert_eq!(
        resolved(&fixture),
        [ended(
            call_id,
            "a payload of the call is not a valid envelope",
            "PAYLOAD_CORRUPT"
        )]
    );
}
