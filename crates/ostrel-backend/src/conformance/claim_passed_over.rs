//! What a claim says it passed over: an invocation another registration of its group may take, as distinct from
//! a queue with nothing for anyone.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;

use super::group_concurrency::{queued_unassigned, responder};
use super::retrying::{ONE_MICROSECOND, create, register_responder};
use super::samples::{
    claim_request, dispatch_to, earlier, group, later, new_call, session, unicast_attempt,
};
use super::scenarios::{GROUP, queue};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{ClaimRequest, Claimed, DispatchSpec, NewCall, Registration};

const AVOIDING: Duration = Duration::from_secs(1);

fn refs(claimed: &Claimed) -> Vec<AttemptRef> {
    claimed
        .invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.clone())
        .collect()
}

async fn claim_all<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
) -> Result<Claimed, ConformanceError> {
    Ok(backend
        .claim_invocations(claim_request(responder, claim_id, 5))
        .await?)
}

/// Queues a new call of [`create`] in the group, which the Session `avoided` may not claim for a second.
async fn queue_avoiding<B: Backend>(
    backend: &FaultyBackend<B>,
    avoided: &str,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(&create(), backend.now().await?);
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                avoid_session: Some(session(avoided)),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    Ok(call)
}

pub async fn f327_a_claim_over_an_invocation_that_avoids_its_session_takes_nothing_and_says_it_passed_over<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = queue_avoiding(backend, "avoided-session").await?;
    let template = new_call(&create(), conformance_start());
    let avoided = register_responder(backend, "avoided-session", &template).await?;

    let at_once = claim_all(backend, &avoided, "at-once").await?;
    assert_eq!(
        (refs(&at_once), at_once.passed_over),
        (Vec::new(), true),
        "a new invocation that avoids the Session is passed over, and the claim says so"
    );
    fixture.clock().set(earlier(
        later(conformance_start(), AVOIDING),
        ONE_MICROSECOND,
    ))?;
    let just_before = claim_all(backend, &avoided, "just-before").await?;
    assert_eq!(
        (refs(&just_before), just_before.passed_over),
        (Vec::new(), true),
        "and so it is one microsecond before it is a second old"
    );
    fixture.clock().set(later(conformance_start(), AVOIDING))?;
    let after = claim_all(backend, &avoided, "after-a-second").await?;
    assert_eq!(
        (refs(&after), after.passed_over),
        (vec![unicast_attempt(call.call_id, 1)], false),
        "a second old it is taken, and nothing is passed over"
    );
    Ok(())
}

pub async fn f328_a_claim_that_finds_nothing_for_anyone_says_it_passed_over_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let template = new_call(&create(), conformance_start());
    let empty = register_responder(backend, "empty-queue", &template).await?;
    let none = claim_all(backend, &empty, "empty").await?;
    assert_eq!(
        (refs(&none), none.passed_over),
        (Vec::new(), false),
        "an empty queue has nothing to pass over"
    );

    let blue_only = new_call(&create(), conformance_start());
    queued_unassigned(backend, &blue_only, Some(vec![group("blue")])).await?;
    let red = responder(backend, "red-session", "red", &[create()]).await?;
    let elsewhere = claim_all(backend, &red, "elsewhere").await?;
    assert_eq!(
        (refs(&elsewhere), elsewhere.passed_over),
        (Vec::new(), false),
        "an invocation that only another group may claim is that group's to wake, not passed over"
    );

    let queue_ttl = Duration::from_secs(5);
    let expiring = new_call(&create(), backend.now().await?);
    backend.admit(expiring.clone()).await?;
    backend
        .dispatch(
            &expiring.call_id,
            dispatch_to(&group(GROUP), later(conformance_start(), queue_ttl)),
        )
        .await?;
    fixture.clock().set(later(conformance_start(), queue_ttl))?;
    let expired = claim_all(backend, &empty, "expired").await?;
    assert_eq!(
        (refs(&expired), expired.passed_over),
        (Vec::new(), false),
        "an invocation whose queue expiry has come is nobody's to take"
    );
    Ok(())
}

pub async fn f329_a_claim_that_took_one_invocation_and_passed_over_another_says_both<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let template = new_call(&create(), conformance_start());
    let avoided = register_responder(backend, "avoided-session", &template).await?;
    queue_avoiding(backend, "avoided-session").await?;
    let takeable = new_call(&create(), backend.now().await?);
    queue(backend, &takeable).await?;

    let claimed = claim_all(backend, &avoided, "both").await?;
    assert_eq!(
        (refs(&claimed), claimed.passed_over),
        (vec![unicast_attempt(takeable.call_id, 1)], true),
        "it takes the invocation it may and says it passed over the one it may not"
    );
    Ok(())
}

pub async fn f330_a_claim_sent_again_answers_what_the_first_answered_it_passed_over<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = queue_avoiding(backend, "avoided-session").await?;
    let template = new_call(&create(), conformance_start());
    let avoided = register_responder(backend, "avoided-session", &template).await?;
    let request: ClaimRequest = claim_request(&avoided, "claim-sent-twice", 5);

    let first = backend.claim_invocations(request.clone()).await?;
    assert_eq!(
        (refs(&first), first.passed_over),
        (Vec::new(), true),
        "the first send passes the invocation over"
    );
    fixture.clock().set(later(conformance_start(), AVOIDING))?;
    let again = backend.claim_invocations(request).await?;
    assert_eq!(
        again, first,
        "a second old now, the same claim id still answers what it answered, passing over included"
    );
    let fresh = claim_all(backend, &avoided, "a-claim-of-its-own").await?;
    assert_eq!(
        (refs(&fresh), fresh.passed_over),
        (vec![unicast_attempt(call.call_id, 1)], false),
        "while a claim of its own takes it: the replay started no attempt"
    );
    Ok(())
}
