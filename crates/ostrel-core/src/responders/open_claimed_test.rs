use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::Clock as _;
use ostrel_backend::types::{
    ForwardedToken, Next, Resolve, ResolveReason, ResolveTarget, RevisionNumber, SpanId,
};
use ostrel_crypto::{ProviderError, Purpose};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, Ts};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Outcome, OutcomeCode, TraceContext};

use super::*;
use crate::payload_seal::{PayloadSeal, Place};
use crate::responders::mod_test::{Fixture, fixture, fixture_reading, with_sessions_sealing};
use crate::test_backend::FakeCall;
use crate::test_seal::{SealRig, reading_rig, seal_rig};
use crate::test_support::{AutoClock, auto_local_clock, backend_clock, op};

const REQUEST: &[u8] = b"the request marker";
const FORWARD: &[u8] = b"the forward marker";
const TOKEN: &[u8] = b"the token marker";
const METADATA: &[u8] = b"the metadata marker";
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
        metadata: Bytes::new(),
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
        claimed.metadata = sealed(rig, &call_id, Purpose::Metadata, METADATA).await;
    } else {
        claimed.payload = Bytes::from_static(REQUEST);
        claimed.forward = Bytes::from_static(FORWARD);
        claimed.metadata = Bytes::from_static(METADATA);
    }
    claimed.forwarded_token = Some(ForwardedToken::new(
        sealed(rig, &call_id, Purpose::Token, TOKEN).await,
    ));
    claimed
}

fn resolved(fixture: &Fixture) -> Vec<Resolve> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            let FakeCall::Resolve(resolve) = call else {
                return None;
            };
            Some(resolve)
        })
        .collect()
}

fn ended(attempt_ref: AttemptRef, detail: &str, detail_code: &str) -> Resolve {
    Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::Internal.into(),
                detail: detail.to_owned(),
                detail_code: detail_code.to_owned(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Attempt(attempt_ref),
        next: Next::Final,
    }
}

#[tokio::test]
async fn an_invocation_of_an_op_that_encrypts_is_opened_for_the_responder() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let claimed = sealed_invocation(&rig, true).await;

    let opened = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect("the invocation opens");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(opened.forward.as_ref(), FORWARD);
    assert_eq!(
        opened.forwarded_token.expect("a token").expose().as_ref(),
        TOKEN
    );
    assert_eq!(opened.metadata.as_ref(), METADATA);
    assert_eq!(resolved(&fixture), Vec::new());
}

#[tokio::test]
async fn an_invocation_of_an_op_that_does_not_encrypt_has_only_its_token_opened() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let claimed = sealed_invocation(&rig, false).await;

    let opened = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect("the invocation opens");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(opened.forward.as_ref(), FORWARD);
    assert_eq!(
        opened.forwarded_token.expect("a token").expose().as_ref(),
        TOKEN
    );
    assert_eq!(opened.metadata.as_ref(), METADATA);
}

#[tokio::test]
async fn without_a_provider_an_invocation_is_delivered_as_claimed() {
    let fixture = fixture().await;
    let mut claimed = claimed(CallId::generate(), ExchangePattern::RequestResponse, false);
    claimed.payload = Bytes::from_static(REQUEST);
    claimed.forward = Bytes::from_static(FORWARD);
    claimed.forwarded_token = Some(ForwardedToken::new(Bytes::from_static(TOKEN)));
    let expected = claimed.clone();

    let opened = with_sessions_sealing!(&fixture, Arc::new(PayloadSeal::disabled()), |sessions| {
        sessions.open_claimed(claimed).await
    })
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
    claimed.metadata = sealed(
        &rig,
        &claimed.attempt_ref.call_id,
        Purpose::Metadata,
        METADATA,
    )
    .await;

    let opened = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect("the invocation opens");

    assert_eq!(opened.payload.as_ref(), b"a stream item");
    assert_eq!(opened.forward.as_ref(), FORWARD);
}

#[tokio::test]
async fn a_payload_whose_key_cannot_be_had_ends_the_call_key_unavailable_through_resolve() {
    let fixture = fixture().await;
    let claimed = sealed_invocation(&seal_rig(), true).await;
    let attempt_ref = claimed.attempt_ref.clone();
    let strangers = seal_rig();

    let refused = with_sessions_sealing!(&fixture, Arc::clone(&strangers.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("the key is not held here");

    assert_eq!(refused, Undeliverable::KeyUnavailable);
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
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
    let attempt_ref = claimed.attempt_ref.clone();

    let refused = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("plain bytes are no envelope");

    assert_eq!(refused, Undeliverable::Corrupt);
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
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
    let attempt_ref = claimed.attempt_ref.clone();

    let refused = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("the forward blob belongs to another call");

    assert_eq!(refused, Undeliverable::Corrupt);
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
            "a payload of the call is not a valid envelope",
            "PAYLOAD_CORRUPT"
        )]
    );
}

fn unavailable() -> ProviderError {
    ProviderError::Unavailable {
        reason: "no route".to_owned(),
    }
}

/// A node whose clocks run on paused time, and an invocation of an op that encrypts, sealed by `rig` and due
/// `due_in` from now.
async fn due_in(due_in: Duration, rig: &SealRig) -> (Fixture, Arc<AutoClock>, Invocation) {
    let backend_time = backend_clock();
    let local = auto_local_clock();
    let fixture = fixture_reading(Arc::clone(&backend_time), Arc::clone(&local) as Arc<_>).await;
    let mut claimed = sealed_invocation(rig, true).await;
    claimed.deadline = Ts::try_from(
        backend_time.now().unix_micros()
            + i64::try_from(due_in.as_micros()).expect("a test duration fits"),
    )
    .expect("a deadline");
    (fixture, local, claimed)
}

#[tokio::test(start_paused = true)]
async fn a_key_the_provider_could_not_give_at_first_is_asked_again_and_the_invocation_is_delivered()
{
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading
        .provider
        .fail_next_unwraps([unavailable(), unavailable()]);
    let (fixture, local, claimed) = due_in(Duration::from_secs(30), &sealing).await;
    let started = local.now();

    let opened = with_sessions_sealing!(&fixture, Arc::clone(&reading.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect("the invocation opens at the third try");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(reading.provider.unwrapped(), 3);
    assert_eq!(
        local.now().unix_micros() - started.unix_micros(),
        100_000,
        "two waits of the backoff floor"
    );
    assert_eq!(resolved(&fixture), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_stays_unavailable_is_asked_until_a_wait_would_leave_under_a_try_floor_of_the_deadline()
 {
    for (due_ms, tries) in [(1000, 19), (999, 18)] {
        let sealing = seal_rig();
        let reading = reading_rig(&sealing);
        reading.provider.fail_next_unwraps(vec![unavailable(); 100]);
        let (fixture, _local, claimed) = due_in(Duration::from_millis(due_ms), &sealing).await;
        let attempt_ref = claimed.attempt_ref.clone();

        let refused = with_sessions_sealing!(&fixture, Arc::clone(&reading.seal), |sessions| {
            sessions.open_claimed(claimed).await
        })
        .expect_err("the key never comes");

        assert_eq!(refused, Undeliverable::KeyUnavailable, "{due_ms} ms");
        assert_eq!(reading.provider.unwrapped(), tries, "{due_ms} ms");
        assert_eq!(
            resolved(&fixture),
            [ended(
                attempt_ref,
                "the key for the call's payloads is unavailable",
                "KEY_UNAVAILABLE"
            )],
            "{due_ms} ms"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_the_provider_refuses_is_not_asked_for_again() {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading.provider.fail_next_unwraps([ProviderError::Refused {
        reason: "key disabled".to_owned(),
    }]);
    let (fixture, _local, claimed) = due_in(Duration::from_secs(30), &sealing).await;
    let attempt_ref = claimed.attempt_ref.clone();

    let refused = with_sessions_sealing!(&fixture, Arc::clone(&reading.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("the key is refused");

    assert_eq!(refused, Undeliverable::KeyUnavailable);
    assert_eq!(reading.provider.unwrapped(), 1);
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
            "the key for the call's payloads is unavailable",
            "KEY_UNAVAILABLE"
        )]
    );
}

#[tokio::test]
async fn metadata_sealed_for_another_purpose_is_corrupt_for_this_one() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let mut claimed = sealed_invocation(&rig, true).await;
    claimed.metadata = sealed(
        &rig,
        &claimed.attempt_ref.call_id,
        Purpose::Forward,
        METADATA,
    )
    .await;
    let attempt_ref = claimed.attempt_ref.clone();

    let refused = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("the metadata was sealed as a forward blob");

    assert_eq!(refused, Undeliverable::Corrupt);
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
            "a payload of the call is not a valid envelope",
            "PAYLOAD_CORRUPT"
        )]
    );
}

#[tokio::test]
async fn metadata_that_is_no_envelope_ends_the_call_payload_corrupt_through_resolve() {
    let fixture = fixture().await;
    let rig = seal_rig();
    let mut claimed = sealed_invocation(&rig, true).await;
    claimed.metadata = Bytes::from_static(METADATA);
    let attempt_ref = claimed.attempt_ref.clone();

    let refused = with_sessions_sealing!(&fixture, Arc::clone(&rig.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("plain metadata is no envelope");

    assert_eq!(refused, Undeliverable::Corrupt);
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
            "a payload of the call is not a valid envelope",
            "PAYLOAD_CORRUPT"
        )]
    );
}
