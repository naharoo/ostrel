//! An invocation that prefers registrations carrying certain labels: a registration that lacks them passes it over
//! for a wait of Backend time and takes it after that, so no call is stranded by a preference.

use std::collections::BTreeMap;
use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_values::NodeId;

use super::broadcast::{broadcast_call, broadcast_to, retry_of_a_branch_answers};
use super::retrying::{ONE_MICROSECOND, SHORT_LEASE, claim_one, create, lost};
use super::samples::{
    claim_request, dispatch_to, earlier, group, later, new_call, redelivery_until, registration,
    session, unicast_attempt,
};
use super::scenarios::{GROUP, record_of};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    CallState, Claimed, CollectRule, DispatchSpec, InstancePreference, NewCall, Next, Registration,
    Target, Transition,
};
use crate::{Backend, BackendError};

const WAIT: Duration = Duration::from_secs(3);

fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn preferring(pairs: &[(&str, &str)]) -> InstancePreference {
    InstancePreference {
        labels: labels(pairs),
        wait: WAIT,
    }
}

fn refs(claimed: &Claimed) -> Vec<AttemptRef> {
    claimed
        .invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.clone())
        .collect()
}

/// A registration of the group's op in a Session of its own, carrying `own` as its labels.
async fn labelled<B: Backend>(
    backend: &FaultyBackend<B>,
    session_name: &str,
    own: &[(&str, &str)],
) -> Result<Registration, ConformanceError> {
    let responder = Registration {
        labels: labels(own),
        ..registration(
            &session(session_name),
            NodeId::generate(),
            &group(GROUP),
            &[create()],
        )
    };
    backend.register(responder.clone()).await?;
    Ok(responder)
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

/// Queues a new call of [`create`] in the group with the preference.
async fn queue_preferring<B: Backend>(
    backend: &FaultyBackend<B>,
    prefer: Option<InstancePreference>,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(&create(), backend.now().await?);
    backend.admit(call.clone()).await?;
    let queued = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                prefer,
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    assert!(matches!(queued, Transition::Applied(_)), "{queued:?}");
    Ok(call)
}

pub async fn f417_a_registration_without_the_preferred_labels_passes_an_invocation_over_for_the_wait_and_takes_it_after<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = queue_preferring(backend, Some(preferring(&[("zone", "b")]))).await?;
    let elsewhere = labelled(backend, "zone-a", &[("zone", "a")]).await?;

    let at_once = claim_all(backend, &elsewhere, "at-once").await?;
    assert_eq!(
        (refs(&at_once), at_once.passed_over),
        (Vec::new(), true),
        "a registration of another zone passes the invocation over, and the claim says so"
    );
    fixture
        .clock()
        .set(earlier(later(conformance_start(), WAIT), ONE_MICROSECOND))?;
    let just_before = claim_all(backend, &elsewhere, "just-before").await?;
    assert_eq!(
        (refs(&just_before), just_before.passed_over),
        (Vec::new(), true),
        "and so it does one microsecond before the wait has passed"
    );
    fixture.clock().set(later(conformance_start(), WAIT))?;
    let after = claim_all(backend, &elsewhere, "after-the-wait").await?;
    assert_eq!(
        (refs(&after), after.passed_over),
        (vec![unicast_attempt(call.call_id, 1)], false),
        "once the wait has passed it takes the invocation, so the preference strands no call"
    );
    Ok(())
}

pub async fn f418_a_registration_carrying_every_preferred_label_takes_the_invocation_at_once_and_one_missing_any_does_not<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let wanted = [("zone", "b"), ("tier", "gold")];
    let _call = queue_preferring(backend, Some(preferring(&wanted))).await?;

    for (name, own) in [
        ("lacks-tier", vec![("zone", "b")]),
        ("other-value", vec![("zone", "b"), ("tier", "silver")]),
        ("lacks-zone", vec![("tier", "gold")]),
        ("no-labels", vec![]),
        (
            "same-name-other-case",
            vec![("zone", "B"), ("tier", "gold")],
        ),
    ] {
        let responder = labelled(backend, name, &own).await?;
        let claimed = claim_all(backend, &responder, name).await?;
        assert_eq!(
            (refs(&claimed), claimed.passed_over),
            (Vec::new(), true),
            "{name} does not carry every label with its value"
        );
    }

    let matching = labelled(
        backend,
        "matches",
        &[("zone", "b"), ("tier", "gold"), ("extra", "x")],
    )
    .await?;
    let taken = claim_all(backend, &matching, "matches").await?;
    assert_eq!(
        (taken.invocations.len(), taken.passed_over),
        (1, false),
        "a registration that carries every label, and others, takes it at once"
    );
    Ok(())
}

pub async fn f419_an_invocation_in_the_unassigned_queue_is_preferred_the_same_and_a_claim_takes_what_it_may_while_passing_over_the_rest<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let elsewhere = labelled(backend, "zone-a", &[("zone", "a")]).await?;

    let unassigned = new_call(&create(), backend.now().await?);
    backend.admit(unassigned.clone()).await?;
    let queued = backend
        .dispatch(
            &unassigned.call_id,
            DispatchSpec {
                prefer: Some(preferring(&[("zone", "b")])),
                target: Target::Unassigned {
                    allowed_groups: None,
                    span_id: super::samples::attempt_span_id(),
                },
                ..dispatch_to(&group(GROUP), unassigned.deadline())
            },
        )
        .await?;
    assert!(matches!(queued, Transition::Applied(_)), "{queued:?}");
    let plain = queue_preferring(backend, None).await?;

    let first = claim_all(backend, &elsewhere, "mixed").await?;
    assert_eq!(
        (refs(&first), first.passed_over),
        (vec![unicast_attempt(plain.call_id, 1)], true),
        "the registration takes the invocation without a preference and passes the preferring one over"
    );
    fixture.clock().set(later(conformance_start(), WAIT))?;
    let after = claim_all(backend, &elsewhere, "after").await?;
    assert_eq!(
        (after.invocations.len(), after.passed_over),
        (1, false),
        "the unassigned invocation is taken once the wait has passed"
    );
    Ok(())
}

pub async fn f420_a_broadcast_dispatch_or_a_branch_retry_with_a_preference_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let refused = broadcast_call(backend.now().await?);
    backend.admit(refused.clone()).await?;
    let spec = broadcast_to(&["a", "b"], Some(CollectRule::All), refused.deadline());

    let answered = backend
        .dispatch(
            &refused.call_id,
            DispatchSpec {
                prefer: Some(preferring(&[("zone", "b")])),
                ..spec.clone()
            },
        )
        .await;

    assert!(
        matches!(answered, Err(BackendError::Invalid { .. })),
        "{answered:?}"
    );
    assert_eq!(
        record_of(backend, &refused.call_id).await?.state,
        CallState::Admitted,
        "and it queued nothing"
    );
    let allowed = backend.dispatch(&refused.call_id, spec).await?;
    assert!(
        matches!(allowed, Transition::Applied(_)),
        "the same dispatch without the preference is applied: {allowed:?}"
    );

    let (retry_with, retry_without) =
        retry_of_a_branch_answers(factory, Some(preferring(&[("zone", "b")]))).await?;
    assert!(
        matches!(retry_with, Err(BackendError::Invalid { .. })),
        "a branch of a Broadcast is retried in its own group and takes no preference: {retry_with:?}"
    );
    assert!(
        matches!(retry_without, Transition::Applied(_)),
        "and the retry without one is applied: {retry_without:?}"
    );
    Ok(())
}

pub async fn f422_an_invocation_the_backend_queues_again_for_a_redelivery_keeps_the_instance_preference_it_was_dispatched_with<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = queue_preferring(backend, Some(preferring(&[("zone", "b")]))).await?;
    let matching = labelled(backend, "zone-b", &[("zone", "b")]).await?;
    let elsewhere = labelled(backend, "zone-a", &[("zone", "a")]).await?;
    let first = claim_one(backend, &matching, "first", SHORT_LEASE).await?;
    assert_eq!(
        first.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call.call_id, 1)),
        "the registration of zone b takes the first attempt at once"
    );

    let lease_ends = later(conformance_start(), SHORT_LEASE);
    fixture.clock().set(lease_ends)?;
    assert!(matches!(
        backend
            .resolve(lost(
                &unicast_attempt(call.call_id, 1),
                redelivery_until(call.deadline())
            ))
            .await?,
        Transition::Applied(_)
    ));

    let passed_over = claim_all(backend, &elsewhere, "elsewhere").await?;
    assert_eq!(
        (refs(&passed_over), passed_over.passed_over),
        (Vec::new(), true),
        "the redelivery prefers zone b as the dispatch did, so zone a passes it over"
    );
    fixture.clock().set(later(lease_ends, WAIT))?;
    let after = claim_all(backend, &elsewhere, "elsewhere-after-the-wait").await?;
    assert_eq!(
        (refs(&after), after.passed_over),
        (vec![unicast_attempt(call.call_id, 2)], false),
        "once the wait has passed since the redelivery was queued zone a takes it"
    );
    Ok(())
}

pub async fn f423_a_preference_whose_wait_is_zero_is_not_whole_microseconds_or_is_beyond_the_time_range_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), backend.now().await?);
    backend.admit(call.clone()).await?;
    let waits = [
        Duration::ZERO,
        WAIT + Duration::from_nanos(500),
        Duration::from_micros(u64::MAX),
        Duration::MAX,
    ];
    for wait in waits {
        let answered = backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    prefer: Some(InstancePreference {
                        labels: labels(&[("zone", "b")]),
                        wait,
                    }),
                    ..dispatch_to(&group(GROUP), call.deadline())
                },
            )
            .await;
        assert!(
            matches!(answered, Err(BackendError::Invalid { .. })),
            "a wait of {wait:?} is refused: {answered:?}"
        );
        assert_eq!(
            record_of(backend, &call.call_id).await?.state,
            CallState::Admitted,
            "and it queued nothing"
        );
    }
    let allowed = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                prefer: Some(preferring(&[("zone", "b")])),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    assert!(
        matches!(allowed, Transition::Applied(_)),
        "a whole wait is applied: {allowed:?}"
    );
    Ok(())
}

pub async fn f427_a_reselected_invocation_keeps_the_instance_preference_it_was_dispatched_with_counted_from_the_reselection<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let expiry = super::reselection::first_expiry();
    let queued = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                prefer: Some(preferring(&[("zone", "b")])),
                ..dispatch_to(&group(GROUP), expiry)
            },
        )
        .await?;
    assert!(matches!(queued, Transition::Applied(_)), "{queued:?}");
    let elsewhere = Registration {
        labels: labels(&[("zone", "a")]),
        ..registration(
            &session("zone-a-of-the-other-group"),
            NodeId::generate(),
            &group("other"),
            &[create()],
        )
    };
    backend.register(elsewhere.clone()).await?;

    fixture.clock().set(expiry)?;
    let reselected = backend
        .resolve(super::reselection::reselect(
            super::reselection::first_attempt(call.call_id),
            "other",
            later(expiry, Duration::from_secs(10)),
        ))
        .await?;
    assert!(
        matches!(reselected, Transition::Applied(_)),
        "{reselected:?}"
    );

    let at_once = claim_all(backend, &elsewhere, "at-once").await?;
    assert_eq!(
        (refs(&at_once), at_once.passed_over),
        (Vec::new(), true),
        "the reselected invocation still prefers zone b, so zone a passes it over"
    );
    fixture
        .clock()
        .set(earlier(later(expiry, WAIT), ONE_MICROSECOND))?;
    let just_before = claim_all(backend, &elsewhere, "just-before").await?;
    assert_eq!(
        (refs(&just_before), just_before.passed_over),
        (Vec::new(), true),
        "the wait is counted from the reselection and not from the first dispatch"
    );
    fixture.clock().set(later(expiry, WAIT))?;
    let after = claim_all(backend, &elsewhere, "after").await?;
    assert_eq!(
        (refs(&after), after.passed_over),
        (vec![unicast_attempt(call.call_id, 1)], false),
        "zone a takes it once the wait has passed since the reselection"
    );
    Ok(())
}

pub async fn f428_a_dispatch_without_a_preference_clears_the_one_a_call_was_dispatched_with_so_its_redelivery_is_claimable_at_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = queue_preferring(backend, Some(preferring(&[("zone", "b")]))).await?;
    let matching = labelled(backend, "zone-b", &[("zone", "b")]).await?;
    let elsewhere = labelled(backend, "zone-a", &[("zone", "a")]).await?;
    let first = claim_one(backend, &matching, "first", SHORT_LEASE).await?;
    assert_eq!(
        first.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call.call_id, 1))
    );
    let retry_at = later(conformance_start(), Duration::from_secs(1));
    drop(
        backend
            .complete(
                &unicast_attempt(call.call_id, 1),
                super::scenarios::app_error(true),
                Next::RetryAt(retry_at),
            )
            .await?,
    );
    fixture.clock().set(retry_at)?;
    let retried = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                attempt: super::retrying::number(2),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    let second = claim_one(backend, &matching, "second", SHORT_LEASE).await?;
    assert_eq!(
        second.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call.call_id, 2)),
        "the retry, dispatched with no preference, goes to the registration that asked first"
    );
    let lease_ends = later(retry_at, SHORT_LEASE);
    fixture.clock().set(lease_ends)?;
    let lost = backend
        .resolve(lost(
            &unicast_attempt(call.call_id, 2),
            redelivery_until(call.deadline()),
        ))
        .await?;
    assert!(matches!(lost, Transition::Applied(_)), "{lost:?}");

    let taken = claim_all(backend, &elsewhere, "elsewhere").await?;
    assert_eq!(
        (taken.invocations.len(), taken.passed_over),
        (1, false),
        "the redelivery carries no preference, because the dispatch before it carried none: zone a takes it at once"
    );
    Ok(())
}
