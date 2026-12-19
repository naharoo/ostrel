use bytes::Bytes;
use ostrel_backend::types::{ForwardedToken, Invocation, RevisionNumber};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};

use super::*;
use crate::state::test_support::{attempt, claim_request, create, registration, ts};

fn invocation() -> Invocation {
    Invocation {
        forwarded_token: None,
        attempt_ref: attempt(CallId::generate(), 1),
        op: create(),
        revision: RevisionNumber::FIRST,
        exchange_pattern: ExchangePattern::RequestResponse,
        deadline: ts(500),
        idempotency_key: None,
        payload: Bytes::from_static(b"request"),
        metadata: Bytes::new(),
        forward: Bytes::new(),
        trace: TraceContext::default(),
        lease_expires_at: ts(200),
        tenant: String::new(),
        declared_errors: Vec::new(),
        progress_interval: None,
        attempt_deadline: None,
        attempt_span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
        encrypt_payloads: false,
    }
}

fn window_micros() -> i64 {
    i64::try_from(CLAIM_REPLAY_WINDOW.as_micros()).unwrap()
}

#[test]
fn a_claim_never_made_is_no_replay() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);

    assert_eq!(
        replays.replay(&request, ClaimedBy::ClaimInvocations, ts(0)),
        Ok(None)
    );
}

#[test]
fn a_remembered_claim_replays_its_invocations_until_its_window_ends() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);
    let invocations = vec![invocation()];
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::complete(invocations.clone()),
        ts(1_000),
    );

    let last_moment = ts(1_000 + window_micros() - 1);

    assert_eq!(
        replays.replay(&request, ClaimedBy::ClaimInvocations, last_moment),
        Ok(Some(Claimed::complete(invocations)))
    );
    assert_eq!(
        replays.replay(
            &request,
            ClaimedBy::ClaimInvocations,
            ts(1_000 + window_micros())
        ),
        Ok(None),
        "a claim id is a new claim once the window has ended"
    );
    assert_eq!(
        replays.replay(&request, ClaimedBy::ClaimInvocations, last_moment),
        Ok(None),
        "an ended window is forgotten"
    );
}

#[test]
fn a_remembered_claim_keeps_no_forwarded_token_of_its_invocations() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);
    let with_token = Invocation {
        forwarded_token: Some(ForwardedToken::new(Bytes::from_static(b"the user token"))),
        ..invocation()
    };
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::complete(vec![with_token.clone()]),
        ts(0),
    );

    let replayed = replays
        .replay(&request, ClaimedBy::ClaimInvocations, ts(1))
        .unwrap()
        .unwrap();

    assert_eq!(
        replayed,
        Claimed::complete(vec![Invocation {
            forwarded_token: None,
            ..with_token
        }])
    );
}

#[test]
fn a_claim_that_took_nothing_replays_as_nothing() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::default(),
        ts(0),
    );

    assert_eq!(
        replays.replay(&request, ClaimedBy::ClaimInvocations, ts(1)),
        Ok(Some(Claimed::default()))
    );
}

#[test]
fn a_claim_id_reused_for_another_claim_is_rejected_naming_it() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::default(),
        ts(0),
    );
    let other = ClaimRequest { max: 3, ..request };

    let error = replays
        .replay(&other, ClaimedBy::ClaimInvocations, ts(1))
        .unwrap_err();

    assert_eq!(
        error,
        ClaimReplayError::Reused {
            claim_id: other.claim_id.clone()
        }
    );
    assert_eq!(error.to_string(), "claim claim-1 was made as another claim");
}

#[test]
fn a_reused_claim_id_is_a_conflict() {
    let error = BackendError::from(ClaimReplayError::Reused {
        claim_id: ClaimId::try_from("claim-1").unwrap(),
    });

    assert!(
        matches!(&error, BackendError::Conflict { detail } if detail == "claim claim-1 was made as another claim"),
        "{error:?}"
    );
}

#[test]
fn a_claim_sent_again_replays_the_first_invocations() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);
    let invocations = vec![invocation()];
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::complete(invocations.clone()),
        ts(0),
    );

    assert_eq!(
        replays.replay(&request, ClaimedBy::ClaimInvocations, ts(1)),
        Ok(Some(Claimed::complete(invocations)))
    );
}

#[test]
fn every_claim_past_the_window_is_forgotten_by_the_next_replay_and_none_inside_it() {
    let mut replays = ClaimReplaysState::default();
    for (number, at) in [(1, 0), (2, 10), (3, 20)] {
        let request = claim_request(
            &registration("s1", "default", &[create()]),
            &format!("claim-{number}"),
            2,
        );
        replays.remember(
            request,
            ClaimedBy::ClaimInvocations,
            Claimed::complete(vec![invocation()]),
            ts(at),
        );
    }
    let other = claim_request(&registration("s1", "default", &[create()]), "other", 2);

    assert_eq!(
        replays.replay(&other, ClaimedBy::ClaimInvocations, ts(window_micros() + 9)),
        Ok(None)
    );
    assert_eq!(
        replays.remembered(),
        2,
        "the claim made at 0 is forgotten, the ones made at 10 and 20 are not"
    );
    assert_eq!(
        replays.replay(
            &other,
            ClaimedBy::ClaimInvocations,
            ts(window_micros() + 21)
        ),
        Ok(None)
    );
    assert_eq!(replays.remembered(), 0);
}

#[test]
fn a_claim_id_remembered_again_later_lives_its_own_window_and_not_the_first() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 2);
    let invocations = vec![invocation()];
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::complete(invocations.clone()),
        ts(0),
    );
    replays.remember(
        request.clone(),
        ClaimedBy::ClaimInvocations,
        Claimed::complete(invocations.clone()),
        ts(1_000),
    );

    assert_eq!(
        replays.replay(
            &request,
            ClaimedBy::ClaimInvocations,
            ts(window_micros() + 500)
        ),
        Ok(Some(Claimed::complete(invocations))),
        "the first remembering is past its window and the second is not"
    );
    assert_eq!(replays.remembered(), 1);
}

#[test]
fn a_claim_id_is_replayed_only_by_the_method_that_made_the_claim() {
    let mut replays = ClaimReplaysState::default();
    let request = claim_request(&registration("s1", "default", &[create()]), "claim-1", 1);
    replays.remember(
        request.clone(),
        ClaimedBy::DispatchAndClaim,
        Claimed::complete(vec![invocation()]),
        ts(0),
    );

    assert_eq!(
        replays.replay(&request, ClaimedBy::ClaimInvocations, ts(1)),
        Err(ClaimReplayError::Reused {
            claim_id: request.claim_id.clone()
        })
    );
    assert!(
        matches!(
            replays.replay(&request, ClaimedBy::DispatchAndClaim, ts(1)),
            Ok(Some(_))
        ),
        "the method that made it still gets its answer"
    );
}
