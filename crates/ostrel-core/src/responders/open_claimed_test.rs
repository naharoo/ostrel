use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    ForwardedToken, Next, Resolve, ResolveReason, ResolveTarget, RevisionNumber, SpanId,
};
use ostrel_backend::{Backend as _, Clock as _, ManualClock};
use ostrel_crypto::{ProviderError, Purpose};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Outcome, OutcomeCode, TraceContext,
};
use ostrel_values::Ts;

use super::*;
use crate::payload_seal::{PayloadSeal, Place};
use crate::responders::mod_test::{
    Fixture, LogBuffer, Running, fixture, fixture_reading, running_on, with_sessions_sealing,
};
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
    sealed_invocation_of(rig, CallId::generate(), encrypt_payloads).await
}

async fn sealed_invocation_of(
    rig: &SealRig,
    call_id: CallId,
    encrypt_payloads: bool,
) -> Invocation {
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

    assert_eq!(refused, NotDelivered::Ended(Undeliverable::KeyUnavailable));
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

    assert_eq!(refused, NotDelivered::Ended(Undeliverable::Corrupt));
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

    assert_eq!(refused, NotDelivered::Ended(Undeliverable::Corrupt));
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

/// A node on paused time whose responder claimed the attempt of a call, and the invocation of that attempt of an
/// op that encrypts, sealed by `rig`, with the Backend's clock.
async fn live_claim(rig: &SealRig) -> (Running, Arc<ManualClock>, Invocation) {
    let (running, backend_time, _local, claimed) = live_claim_timed(rig).await;
    (running, backend_time, claimed)
}

/// Like `live_claim`, with the node's local clock too.
async fn live_claim_timed(
    rig: &SealRig,
) -> (Running, Arc<ManualClock>, Arc<AutoClock>, Invocation) {
    let backend_time = backend_clock();
    let local = auto_local_clock();
    let fixture = fixture_reading(Arc::clone(&backend_time), Arc::clone(&local) as Arc<_>).await;
    let running = running_on(fixture).await;
    let mut claimed = sealed_invocation_of(rig, running.call_id, true).await;
    claimed.attempt_ref = running.attempt.clone();
    claimed.deadline =
        Ts::try_from(backend_time.now().unix_micros() + 3_600_000_000).expect("a deadline");
    running.fixture.backend.take_calls();
    (running, backend_time, local, claimed)
}

fn lease_of(running: &Running) -> Ts {
    running
        .fixture
        .backend
        .attempt_of(&running.call_id)
        .expect("the attempt is claimed")
        .lease_expires_at
}

fn lease_lost(attempt: AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt),
        next: Next::Final,
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_the_provider_could_not_give_at_first_is_asked_again_and_the_invocation_is_delivered()
{
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading
        .provider
        .fail_next_unwraps([unavailable(), unavailable()]);
    let (running, _backend_time, claimed) = live_claim(&sealing).await;

    let opened = with_sessions_sealing!(&running.fixture, Arc::clone(&reading.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect("the invocation opens at the third try");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(reading.provider.unwrapped(), 3);
    assert_eq!(resolved(&running.fixture), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn a_key_asked_for_again_waits_the_backoff_floor_between_its_tries() {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading
        .provider
        .fail_next_unwraps([unavailable(), unavailable()]);
    let (running, _backend_time, local, claimed) = live_claim_timed(&sealing).await;
    let started = local.now();

    with_sessions_sealing!(&running.fixture, Arc::clone(&reading.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect("the invocation opens at the third try");

    assert_eq!(
        local.now().unix_micros() - started.unix_micros(),
        100_000,
        "two waits of the backoff floor"
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_the_backend_gave_up_while_its_key_was_awaited_is_not_delivered_and_ends_nothing()
 {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading.provider.fail_next_unwraps([unavailable()]);
    let hold = reading.provider.hold_next_unwrap();
    let (running, backend_time, claimed) = live_claim(&sealing).await;
    let attempt = running.attempt.clone();
    let lease = lease_of(&running);

    let refused = with_sessions_sealing!(&running.fixture, Arc::clone(&reading.seal), |sessions| {
        let opening = sessions.open_claimed(claimed);
        let meanwhile = async {
            hold.reached
                .await
                .expect("the provider is asked a second time");
            backend_time.set(lease).expect("the clock moves forward");
            running
                .fixture
                .backend
                .resolve(lease_lost(attempt.clone()))
                .await
                .expect("the Backend gives the attempt up");
            hold.release.send(()).expect("the opening still waits");
        };
        tokio::join!(opening, meanwhile).0
    })
    .expect_err("the attempt is gone");

    assert_eq!(refused, NotDelivered::AttemptGone);
    assert_eq!(reading.provider.unwrapped(), 2);
    assert_eq!(resolved(&running.fixture), [lease_lost(attempt)]);
}

#[tokio::test(start_paused = true)]
async fn an_attempt_whose_lease_ran_out_while_its_key_was_awaited_is_not_delivered_even_before_it_is_given_up()
 {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading.provider.fail_next_unwraps([unavailable()]);
    let hold = reading.provider.hold_next_unwrap();
    let (running, backend_time, claimed) = live_claim(&sealing).await;
    let lease = lease_of(&running);

    let refused = with_sessions_sealing!(&running.fixture, Arc::clone(&reading.seal), |sessions| {
        let opening = sessions.open_claimed(claimed);
        let meanwhile = async {
            hold.reached
                .await
                .expect("the provider is asked a second time");
            backend_time.set(lease).expect("the clock moves forward");
            hold.release.send(()).expect("the opening still waits");
        };
        tokio::join!(opening, meanwhile).0
    })
    .expect_err("the lease ran out");

    assert_eq!(refused, NotDelivered::AttemptGone);
    assert_eq!(resolved(&running.fixture), Vec::new());
    assert_eq!(
        running
            .fixture
            .backend
            .attempt_of(&running.call_id)
            .map(|attempt| attempt.ended_at),
        Some(None),
        "nothing ended the attempt"
    );
}

#[tokio::test(start_paused = true)]
async fn an_attempt_whose_lease_runs_out_a_microsecond_later_is_delivered_after_its_key_was_awaited()
 {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading.provider.fail_next_unwraps([unavailable()]);
    let hold = reading.provider.hold_next_unwrap();
    let (running, backend_time, claimed) = live_claim(&sealing).await;
    let just_before = Ts::try_from(lease_of(&running).unix_micros() - 1).expect("an instant");

    let opened = with_sessions_sealing!(&running.fixture, Arc::clone(&reading.seal), |sessions| {
        let opening = sessions.open_claimed(claimed);
        let meanwhile = async {
            hold.reached
                .await
                .expect("the provider is asked a second time");
            backend_time
                .set(just_before)
                .expect("the clock moves forward");
            hold.release.send(()).expect("the opening still waits");
        };
        tokio::join!(opening, meanwhile).0
    })
    .expect("the attempt still has its lease");

    assert_eq!(opened.payload.as_ref(), REQUEST);
    assert_eq!(resolved(&running.fixture), Vec::new());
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

        assert_eq!(
            refused,
            NotDelivered::Ended(Undeliverable::KeyUnavailable),
            "{due_ms} ms"
        );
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

    assert_eq!(refused, NotDelivered::Ended(Undeliverable::KeyUnavailable));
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

    assert_eq!(refused, NotDelivered::Ended(Undeliverable::Corrupt));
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

    assert_eq!(refused, NotDelivered::Ended(Undeliverable::Corrupt));
    assert_eq!(
        resolved(&fixture),
        [ended(
            attempt_ref,
            "a payload of the call is not a valid envelope",
            "PAYLOAD_CORRUPT"
        )]
    );
}

const TRACE_ID: &str = "0af7651916cd43dd8448eb211c80319c";
const ATTEMPT_SPAN: &str = "b7ad6b7169203331";

fn in_trace(mut claimed: Invocation) -> Invocation {
    claimed.trace = TraceContext {
        traceparent: format!("00-{TRACE_ID}-{ATTEMPT_SPAN}-01"),
        ..TraceContext::default()
    };
    claimed
}

fn logging() -> (LogBuffer, tracing::subscriber::DefaultGuard) {
    let log = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .finish();
    (log, crate::test_support::set_logger(subscriber))
}

fn line_with(log: &str, words: &str) -> String {
    log.lines()
        .find(|line| line.contains(words))
        .unwrap_or_else(|| panic!("no line says {words:?}: {log}"))
        .to_owned()
}

#[tokio::test]
async fn the_line_of_a_call_ended_for_a_payload_that_cannot_be_opened_carries_the_trace_of_its_invocation()
 {
    let fixture = fixture().await;
    let claimed = in_trace(sealed_invocation(&seal_rig(), true).await);
    let strangers = seal_rig();
    let (log, _installed) = logging();

    with_sessions_sealing!(&fixture, Arc::clone(&strangers.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("the key is not held here");

    let line = line_with(&log.text(), "its payloads cannot be opened");
    assert!(
        line.contains(&format!("trace_id={TRACE_ID}"))
            && line.contains(&format!("span_id={ATTEMPT_SPAN}")),
        "{line}"
    );
}

#[tokio::test]
async fn the_line_of_a_call_ended_for_an_invocation_without_a_trace_carries_none() {
    let fixture = fixture().await;
    let claimed = sealed_invocation(&seal_rig(), true).await;
    let strangers = seal_rig();
    let (log, _installed) = logging();

    with_sessions_sealing!(&fixture, Arc::clone(&strangers.seal), |sessions| {
        sessions.open_claimed(claimed).await
    })
    .expect_err("the key is not held here");

    let line = line_with(&log.text(), "its payloads cannot be opened");
    assert!(!line.contains("trace_id="), "{line}");
}

#[tokio::test]
async fn the_line_of_an_attempt_given_up_while_its_key_was_awaited_carries_the_trace_of_its_invocation()
 {
    let sealing = seal_rig();
    let reading = reading_rig(&sealing);
    reading.provider.fail_next_unwraps([unavailable()]);
    let hold = reading.provider.hold_next_unwrap();
    let (running, backend_time, claimed) = live_claim(&sealing).await;
    let claimed = in_trace(claimed);
    let attempt = running.attempt.clone();
    let lease = lease_of(&running);
    let (log, _installed) = logging();

    with_sessions_sealing!(&running.fixture, Arc::clone(&reading.seal), |sessions| {
        let opening = sessions.open_claimed(claimed);
        let meanwhile = async {
            hold.reached
                .await
                .expect("the provider is asked a second time");
            backend_time.set(lease).expect("the clock moves forward");
            running
                .fixture
                .backend
                .resolve(lease_lost(attempt.clone()))
                .await
                .expect("the Backend gives the attempt up");
            hold.release.send(()).expect("the opening still waits");
        };
        tokio::join!(opening, meanwhile).0
    })
    .expect_err("the attempt is gone");

    let line = line_with(&log.text(), "no longer live after the wait for its key");
    assert!(
        line.contains(&format!("trace_id={TRACE_ID}"))
            && line.contains(&format!("span_id={ATTEMPT_SPAN}")),
        "{line}"
    );
}
