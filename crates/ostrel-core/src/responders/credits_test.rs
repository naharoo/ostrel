use std::time::Duration;

use ostrel_config::CapsConfig;
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, OpId};

use super::*;

/// What a claim made now asks for: the credits the registration has.
fn credits_asked(held: &SessionRegistrations, reg_id: &RegId) -> NonZeroU32 {
    NonZeroU32::new(
        held.claim_entry(reg_id)
            .expect("the Session holds it")
            .held_credits(),
    )
    .expect("a claim is made with a credit")
}

fn capacity(capacity: u32) -> Capacity {
    Capacity::new(capacity, &CapsConfig::default()).expect("the test capacity is within the cap")
}

fn session() -> SessionId {
    SessionId::try_from("session-1").expect("the test session id is not empty")
}

fn attempt() -> AttemptRef {
    AttemptRef {
        call_id: CallId::generate(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    }
}

/// A Session holding one registration of `capacity` invocations.
fn holding(capacity_of: u32) -> (SessionRegistrations, RegId) {
    let mut held = SessionRegistrations::default();
    let reg_id = RegId::generate();
    held.hold(reg_id, capacity(capacity_of));
    (held, reg_id)
}

/// The registration's seat takes a credit for an invocation the node claims in the step of a dispatch, as
/// `LocalSeats::reserve` does. Whether there was one.
fn seat_takes_a_credit(held: &SessionRegistrations, reg_id: &RegId) -> bool {
    held.seat_credits(reg_id)
        .expect("the Session holds the registration")
        .take_for_seat()
}

/// Books an invocation the registration's own seat took.
fn delivered_through_its_seat(
    held: &mut SessionRegistrations,
    reg_id: &RegId,
    attempt: AttemptRef,
) -> LocalBooking {
    let spent_from = held
        .seat_credits(reg_id)
        .expect("the Session holds the registration");
    held.delivered_locally(reg_id, attempt, &spent_from)
}

fn claimable(held: &SessionRegistrations, reg_id: &RegId) -> u32 {
    held.claimable(reg_id)
        .expect("the Session holds the registration")
        .map_or(0, NonZeroU32::get)
}

#[test]
fn a_session_starts_holding_no_registration() {
    let mut held = SessionRegistrations::default();
    let reg_id = RegId::generate();

    assert_eq!(held.count(), 0);
    assert!(!held.holds(&reg_id));
    assert_eq!(held.renewals(), Vec::new());
    assert_eq!(held.claimable(&reg_id), Err(UnknownRegistration { reg_id }));
    assert_eq!(
        held.grant_more(&reg_id, 1),
        Err(UnknownRegistration { reg_id })
    );
    assert_eq!(held.release(&reg_id), Err(UnknownRegistration { reg_id }));
    assert_eq!(
        held.claim_id(&session(), &reg_id),
        Err(UnknownRegistration { reg_id })
    );
}

#[test]
fn a_registration_the_session_holds_starts_with_no_credits() {
    let (held, reg_id) = holding(4);

    assert_eq!(held.count(), 1);
    assert!(held.holds(&reg_id));
    assert_eq!(claimable(&held, &reg_id), 0);
    assert_eq!(
        held.renewals(),
        vec![RegRenewal {
            reg_id,
            advertised_credits: 0
        }]
    );
}

#[test]
fn zero_credits_claim_nothing() {
    let (held, reg_id) = holding(4);

    assert_eq!(
        held.claimable(&reg_id),
        Ok(None),
        "a registration without credits claims nothing"
    );
}

#[test]
fn credits_are_additive_per_registration() {
    let (mut held, reg_id) = holding(8);

    let first = held.grant_more(&reg_id, 2).expect("the Session holds it");
    let second = held.grant_more(&reg_id, 3).expect("the Session holds it");

    assert_eq!(
        first,
        Granted {
            credits: 2,
            refused: 0
        }
    );
    assert_eq!(
        second,
        Granted {
            credits: 5,
            refused: 0
        }
    );
    assert_eq!(claimable(&held, &reg_id), 5);
}

#[test]
fn credits_never_rise_over_the_registrations_capacity() {
    let (mut held, reg_id) = holding(4);

    let granted = held.grant_more(&reg_id, 7).expect("the Session holds it");

    assert_eq!(
        granted,
        Granted {
            credits: 4,
            refused: 3
        }
    );
    assert_eq!(claimable(&held, &reg_id), 4);
}

#[test]
fn credits_never_rise_over_the_capacity_the_attempts_in_flight_leave() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    held.claimed(&reg_id, [attempt(), attempt(), attempt()])
        .expect("the Session holds it");

    let granted = held.grant_more(&reg_id, 4).expect("the Session holds it");

    assert_eq!(
        granted,
        Granted {
            credits: 1,
            refused: 4
        },
        "the one credit left over from the claim is already all the free capacity"
    );
}

#[test]
fn a_claimed_attempt_spends_a_credit_and_counts_as_in_flight() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");

    held.claimed(&reg_id, [attempt(), attempt()])
        .expect("the Session holds it");

    assert_eq!(claimable(&held, &reg_id), 2);
    assert_eq!(
        held.renewals(),
        vec![RegRenewal {
            reg_id,
            advertised_credits: 2
        }]
    );
}

#[test]
fn an_attempt_delivered_locally_spends_the_credit_its_seat_took_and_counts_as_in_flight() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");
    let running = attempt();
    assert!(seat_takes_a_credit(&held, &reg_id));

    assert_eq!(
        delivered_through_its_seat(&mut held, &reg_id, running.clone()),
        LocalBooking::Booked
    );

    assert_eq!(claimable(&held, &reg_id), 2);
    assert!(held.holds_attempt(&running));
    assert_eq!(
        held.renewals(),
        vec![RegRenewal {
            reg_id,
            advertised_credits: 2
        }]
    );
    assert!(held.ended(&running), "the attempt is the Session's to end");
    assert_eq!(
        held.grant_more(&reg_id, 2),
        Ok(Granted {
            credits: 4,
            refused: 0
        }),
        "its end freed the capacity it held"
    );
}

#[test]
fn an_attempt_delivered_locally_is_no_claim_so_the_claims_numbering_stays() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let before = held
        .claim_id(&session(), &reg_id)
        .expect("the Session holds it");

    assert_eq!(
        delivered_through_its_seat(&mut held, &reg_id, attempt()),
        LocalBooking::Booked
    );

    assert_eq!(
        held.claim_id(&session(), &reg_id)
            .expect("the Session holds it"),
        before
    );
}

#[test]
fn an_attempt_delivered_locally_leaves_the_claim_whose_answer_is_unknown_to_be_repeated() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        NonZeroU32::new(2).expect("two"),
    )
    .expect("the Session holds it");

    assert_eq!(
        delivered_through_its_seat(&mut held, &reg_id, attempt()),
        LocalBooking::Booked
    );

    assert_eq!(held.unanswered_claims(), vec![reg_id]);
}

#[test]
fn an_attempt_delivered_locally_with_no_credit_left_spends_none_and_still_counts() {
    let (mut held, reg_id) = holding(4);
    let running = attempt();

    assert_eq!(
        delivered_through_its_seat(&mut held, &reg_id, running.clone()),
        LocalBooking::Booked
    );

    assert_eq!(claimable(&held, &reg_id), 0);
    assert!(held.holds_attempt(&running));
}

#[test]
fn an_attempt_delivered_locally_to_a_registration_the_session_gave_up_stays_with_the_session() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let spent_from = held.seat_credits(&reg_id).expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");
    let running = attempt();

    assert_eq!(
        held.delivered_locally(&reg_id, running.clone(), &spent_from),
        LocalBooking::Rehomed
    );

    assert!(
        held.holds_attempt(&running),
        "its heartbeat keeps the lease"
    );
    assert_eq!(held.renewals(), Vec::new());
    assert!(held.ended(&running));
}

#[test]
fn an_attempt_delivered_locally_to_a_registration_the_session_never_held_stays_with_the_session() {
    let mut held = SessionRegistrations::default();
    let running = attempt();

    assert_eq!(
        held.delivered_locally(
            &RegId::generate(),
            running.clone(),
            &UnpromisedCredits::granted(0)
        ),
        LocalBooking::Rehomed
    );

    assert!(held.holds_attempt(&running));
}

#[test]
fn an_ended_attempt_frees_the_capacity_it_held_without_returning_its_credit() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let running = attempt();
    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");

    let ended = held.ended(&running);

    assert!(ended, "the Session claimed the attempt");
    assert_eq!(claimable(&held, &reg_id), 3);
    assert_eq!(
        held.grant_more(&reg_id, 1),
        Ok(Granted {
            credits: 4,
            refused: 0
        }),
        "the ended attempt left room for one more credit"
    );
}

#[test]
fn an_attempt_the_session_never_claimed_ends_nothing() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    held.claimed(&reg_id, [attempt()])
        .expect("the Session holds it");

    assert!(!held.ended(&attempt()));
    assert_eq!(claimable(&held, &reg_id), 3);
}

#[test]
fn an_attempt_ends_only_once() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let running = attempt();
    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");
    held.ended(&running);

    assert!(!held.ended(&running));
    assert_eq!(
        held.grant_more(&reg_id, 4),
        Ok(Granted {
            credits: 4,
            refused: 3
        }),
        "the attempt freed its capacity once"
    );
}

#[test]
fn the_credits_of_every_registration_are_renewed_together() {
    let mut held = SessionRegistrations::default();
    let first = RegId::generate();
    let second = RegId::generate();
    held.hold(first, capacity(4));
    held.hold(second, capacity(2));
    held.grant_more(&first, 3).expect("the Session holds it");
    held.grant_more(&second, 1).expect("the Session holds it");

    let mut renewals = held.renewals();
    renewals.sort_by_key(|renewal| renewal.reg_id);

    let mut expected = vec![
        RegRenewal {
            reg_id: first,
            advertised_credits: 3,
        },
        RegRenewal {
            reg_id: second,
            advertised_credits: 1,
        },
    ];
    expected.sort_by_key(|renewal| renewal.reg_id);
    assert_eq!(renewals, expected);
    assert_eq!(held.count(), 2);
}

#[test]
fn a_resumed_registration_takes_its_new_capacity_and_keeps_its_credits() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");

    held.hold(reg_id, capacity(8));

    assert_eq!(held.count(), 1);
    assert_eq!(claimable(&held, &reg_id), 4);
    assert_eq!(
        held.grant_more(&reg_id, 8),
        Ok(Granted {
            credits: 8,
            refused: 4
        })
    );
}

#[test]
fn a_released_registration_leaves_the_session() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");

    held.release(&reg_id).expect("the Session holds it");

    assert_eq!(held.count(), 0);
    assert!(!held.holds(&reg_id));
    assert_eq!(held.renewals(), Vec::new());
}

#[test]
fn a_released_registration_leaves_the_attempts_it_claimed_with_the_session() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let running = attempt();
    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");

    held.release(&reg_id).expect("the Session holds it");

    assert!(held.holds_attempt(&running));
    assert_eq!(held.count(), 0);
    assert_eq!(held.renewals(), Vec::new());
}

#[test]
fn an_attempt_of_a_released_registration_ends_once_and_returns_no_credit() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let running = attempt();
    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");

    let first = held.ended(&running);
    let second = held.ended(&running);

    assert!(first);
    assert!(!second);
    assert!(!held.holds_attempt(&running));
    assert_eq!(held.renewals(), Vec::new());
    assert_eq!(
        held.grant_more(&reg_id, 1),
        Err(UnknownRegistration { reg_id })
    );
}

#[test]
fn the_attempts_of_a_registration_released_with_an_unanswered_claim_stay_with_the_session() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let running = attempt();
    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");

    assert!(held.holds_attempt(&running));
    held.claimed(&reg_id, [attempt()])
        .expect("the answered claim is booked");
    assert!(held.holds_attempt(&running));
    assert!(held.ended(&running));
    assert!(!held.holds_attempt(&running));
}

#[test]
fn a_registration_taken_again_after_its_release_starts_empty_while_the_session_still_holds_the_attempts_of_the_first()
 {
    let (mut held, reg_id) = holding(2);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let running = attempt();
    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");

    held.hold(reg_id, capacity(2));

    assert_eq!(claimable(&held, &reg_id), 0);
    assert_eq!(
        held.grant_more(&reg_id, 2),
        Ok(Granted {
            credits: 2,
            refused: 0
        })
    );
    assert!(held.holds_attempt(&running));
}

#[test]
fn a_registrations_claim_id_advances_only_once_a_claim_succeeded() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");

    let first = held
        .claim_id(&session(), &reg_id)
        .expect("the Session holds it");
    let repeated = held
        .claim_id(&session(), &reg_id)
        .expect("the Session holds it");
    held.claimed(&reg_id, [attempt()])
        .expect("the Session holds it");
    let next = held
        .claim_id(&session(), &reg_id)
        .expect("the Session holds it");

    assert_eq!(
        repeated, first,
        "a claim the node repeats carries the same claim id, so the Backend replays it"
    );
    assert_ne!(next, first);
}

#[test]
fn a_claim_that_took_nothing_still_advances_the_claim_id() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    let first = held
        .claim_id(&session(), &reg_id)
        .expect("the Session holds it");

    held.claimed(&reg_id, []).expect("the Session holds it");

    assert_ne!(
        held.claim_id(&session(), &reg_id)
            .expect("the Session holds it"),
        first,
        "the Backend answered the claim, so its id is spent"
    );
}

/// The monotonic reading when a claim was first tried.
fn first_try() -> Duration {
    Duration::from_secs(1_000)
}

/// The monotonic reading `after` the first try of a claim.
fn after_the_first_try(after: Duration) -> Duration {
    first_try() + after
}

fn answer_lost() -> BackendError {
    BackendError::Ambiguous {
        source: "the connection dropped".into(),
    }
}

fn pending(held: &mut SessionRegistrations, reg_id: &RegId) -> Option<(ClaimId, u32)> {
    held.pending_claim(&session(), reg_id)
        .expect("the Session holds it")
        .map(|pending| (pending.claim_id, pending.max.get()))
}

#[test]
fn a_registration_with_no_credits_and_no_lost_claim_has_no_claim_to_make() {
    let (mut held, reg_id) = holding(4);

    assert_eq!(pending(&mut held, &reg_id), None);
    assert_eq!(held.unanswered_claims(), Vec::new());
}

#[test]
fn a_registrations_claim_takes_as_many_invocations_as_it_has_credits() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");

    let (claim_id, max) = pending(&mut held, &reg_id).expect("it has credits");

    assert_eq!(max, 3);
    assert_eq!(
        claim_id,
        held.claim_id(&session(), &reg_id)
            .expect("the Session holds it")
    );
}

#[test]
fn a_claim_whose_answer_was_lost_is_repeated_as_it_was_made_whatever_the_credits_became() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");

    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.grant_more(&reg_id, 1).expect("the Session holds it");

    assert_eq!(held.unanswered_claims(), vec![reg_id]);
    assert_eq!(pending(&mut held, &reg_id), Some(first));
}

#[test]
fn a_second_lost_answer_keeps_the_claim_the_first_one_was() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.grant_more(&reg_id, 1).expect("the Session holds it");

    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    assert_eq!(pending(&mut held, &reg_id), Some(first));
}

#[test]
fn a_claim_answered_settles_the_claim_whose_answer_was_lost() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    held.claimed(&reg_id, [attempt()])
        .expect("the Session holds it");

    assert_eq!(held.unanswered_claims(), Vec::new());
    assert_eq!(
        pending(&mut held, &reg_id).map(|(_, max)| max),
        Some(1),
        "the next claim is a new one with the credit that is left"
    );
}

#[test]
fn a_failure_that_proves_the_claim_took_nothing_leaves_no_claim_unanswered() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let failures = [
        BackendError::NotExecuted {
            source: "never sent".into(),
        },
        BackendError::Conflict {
            detail: "out of step".to_owned(),
        },
        BackendError::Invalid {
            detail: "refused".to_owned(),
        },
    ];

    for failure in failures {
        held.claim_failed_asking_for(
            &reg_id,
            &failure,
            first_try(),
            None,
            credits_asked(&held, &reg_id),
        )
        .expect("the Session holds it");

        assert_eq!(held.unanswered_claims(), Vec::new(), "{failure}");
    }
}

#[test]
fn a_registration_the_session_does_not_hold_has_no_claim_to_settle() {
    let mut held = SessionRegistrations::default();
    let reg_id = RegId::generate();

    assert_eq!(
        held.pending_claim(&session(), &reg_id),
        Err(UnknownRegistration { reg_id })
    );
    assert_eq!(
        held.claim_failed_asking_for(&reg_id, &answer_lost(), first_try(), None, NonZeroU32::MIN),
        Err(UnknownRegistration { reg_id })
    );
}

#[test]
fn a_session_that_stopped_its_credits_advertises_none_for_any_registration() {
    let mut held = SessionRegistrations::default();
    let first = RegId::generate();
    let second = RegId::generate();
    held.hold(first, capacity(4));
    held.hold(second, capacity(4));
    held.grant_more(&first, 3).expect("the Session holds it");
    held.grant_more(&second, 1).expect("the Session holds it");
    assert!(!held.credits_stopped());

    held.stop_credits();

    assert!(held.credits_stopped());
    assert_eq!(
        held.renewals(),
        vec![
            RegRenewal {
                reg_id: first,
                advertised_credits: 0
            },
            RegRenewal {
                reg_id: second,
                advertised_credits: 0
            }
        ]
    );
    assert_eq!(claimable(&held, &first), 0);
}

#[test]
fn a_grant_for_a_registration_the_session_does_not_hold_is_unknown_even_after_the_credits_stopped()
{
    let mut held = SessionRegistrations::default();
    let reg_id = RegId::generate();
    held.stop_credits();

    assert_eq!(
        held.grant_more(&reg_id, 1),
        Err(UnknownRegistration { reg_id })
    );
}

#[test]
fn a_claim_whose_answer_was_lost_is_repeated_after_the_credits_stopped() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    held.stop_credits();

    assert_eq!(pending(&mut held, &reg_id), Some(first));
}

#[test]
fn a_claim_that_was_never_made_is_not_made_once_the_credits_stopped() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");

    held.stop_credits();

    assert_eq!(pending(&mut held, &reg_id), None);
}

#[test]
fn the_claim_ids_of_two_registrations_never_meet() {
    let mut held = SessionRegistrations::default();
    let first = RegId::generate();
    let second = RegId::generate();
    held.hold(first, capacity(4));
    held.hold(second, capacity(4));

    assert_ne!(
        held.claim_id(&session(), &first)
            .expect("the Session holds it"),
        held.claim_id(&session(), &second)
            .expect("the Session holds it")
    );
}

#[test]
fn the_claim_ids_of_one_registration_on_two_sessions_never_meet() {
    let (held, reg_id) = holding(4);
    let resumed = SessionId::try_from("session-2").expect("the test session id is not empty");

    assert_ne!(
        held.claim_id(&session(), &reg_id)
            .expect("the Session holds it"),
        held.claim_id(&resumed, &reg_id)
            .expect("the Session holds it"),
        "a resumed Session counts its claims from zero, and the Backend keeps the claims of the one before"
    );
}

#[test]
fn a_session_holds_an_attempt_from_its_claim_until_it_ends_and_never_one_it_did_not_claim() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).unwrap();
    let (claimed, other) = (attempt(), attempt());
    assert!(!held.holds_attempt(&claimed), "nothing claimed yet");

    held.claimed(&reg_id, [claimed.clone()]).unwrap();

    assert!(held.holds_attempt(&claimed));
    assert!(!held.holds_attempt(&other));
    assert!(held.ended(&claimed));
    assert!(
        !held.holds_attempt(&claimed),
        "an ended attempt is not held"
    );
}

fn internal_failure() -> BackendError {
    BackendError::Internal {
        source: "the script failed after it wrote".into(),
    }
}

#[test]
fn an_internal_failure_of_a_claim_leaves_its_answer_unknown_and_the_claim_is_repeated_as_it_was_made()
 {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");

    held.claim_failed_asking_for(
        &reg_id,
        &internal_failure(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.grant_more(&reg_id, 1).expect("the Session holds it");

    assert_eq!(held.unanswered_claims(), vec![reg_id]);
    assert_eq!(pending(&mut held, &reg_id), Some(first));
}

#[test]
fn an_answered_repeat_settles_the_claim_and_its_invocations_are_booked() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &internal_failure(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    assert_eq!(held.unanswered_claims(), vec![reg_id]);
    let granted = attempt();

    held.claimed(&reg_id, [granted.clone()])
        .expect("the Session holds it");

    assert_eq!(
        held.unanswered_claims(),
        Vec::new(),
        "an answered repeat settles"
    );
    assert!(held.holds_attempt(&granted));
}

#[test]
fn a_registration_given_up_with_a_claim_whose_answer_is_unknown_keeps_that_claim_to_repeat() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    held.release(&reg_id).expect("the Session holds it");

    assert_eq!(held.unanswered_claims(), vec![reg_id]);
    assert_eq!(pending(&mut held, &reg_id), Some(first));
    assert!(!held.holds(&reg_id), "the registration itself is given up");
    assert_eq!(held.count(), 0);
    assert_eq!(held.renewals(), Vec::new());
    assert_eq!(
        held.grant_more(&reg_id, 1),
        Err(UnknownRegistration { reg_id }),
        "nothing more is granted to it"
    );
}

#[test]
fn what_the_repeat_of_a_given_up_registrations_claim_returns_is_held_by_the_session_and_the_claim_settles()
 {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");
    let granted = attempt();

    held.claimed(&reg_id, [granted.clone()])
        .expect("the claim of a given-up registration is still answered");

    assert_eq!(held.unanswered_claims(), Vec::new());
    assert!(held.holds_attempt(&granted));
    assert!(held.ended(&granted));
    assert_eq!(
        held.pending_claim(&session(), &reg_id),
        Err(UnknownRegistration { reg_id }),
        "nothing is left of the registration"
    );
}

#[test]
fn a_registration_given_up_with_no_claim_unanswered_is_gone() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");

    held.release(&reg_id).expect("the Session holds it");

    assert_eq!(held.unanswered_claims(), Vec::new());
    assert_eq!(
        held.pending_claim(&session(), &reg_id),
        Err(UnknownRegistration { reg_id })
    );
}

/// The window a claim is repeated within: one microsecond short of it.
fn just_inside_the_window() -> Duration {
    CLAIM_REPLAY_WINDOW
        .checked_sub(Duration::from_micros(1))
        .expect("the window is longer than a microsecond")
}

fn given_up(held: &mut SessionRegistrations, at: Duration) -> Vec<(RegId, ClaimId)> {
    held.give_up_stale_claims(&session(), at)
        .into_iter()
        .map(|given_up| (given_up.reg_id, given_up.claim_id))
        .collect()
}

#[test]
fn a_claim_whose_answer_is_unknown_is_repeated_up_to_the_edge_of_the_replay_window() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    let given = given_up(&mut held, after_the_first_try(just_inside_the_window()));

    assert_eq!(given, Vec::new());
    assert_eq!(held.unanswered_claims(), vec![reg_id]);
    assert_eq!(pending(&mut held, &reg_id), Some(first));
}

#[test]
fn a_claim_whose_answer_is_unknown_is_given_up_when_the_replay_window_has_passed() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let (claim_id, _max) = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    let given = given_up(&mut held, after_the_first_try(CLAIM_REPLAY_WINDOW));

    assert_eq!(given, vec![(reg_id, claim_id)]);
    assert_eq!(
        held.unanswered_claims(),
        Vec::new(),
        "a drain counts it as answered"
    );
}

#[test]
fn a_claim_given_up_frees_its_registration_to_claim_afresh_under_a_new_claim_id() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let (first_id, _max) = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &internal_failure(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    given_up(&mut held, after_the_first_try(CLAIM_REPLAY_WINDOW));

    let (next_id, max) =
        pending(&mut held, &reg_id).expect("the registration still has its credits");

    assert_ne!(next_id, first_id);
    assert_eq!(max, 2);
}

#[test]
fn a_second_failure_of_the_repeat_does_not_move_the_window() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        after_the_first_try(Duration::from_secs(30)),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    let given = given_up(&mut held, after_the_first_try(CLAIM_REPLAY_WINDOW));

    assert_eq!(given.len(), 1, "the window runs from the first try");
}

#[test]
fn a_registration_with_a_claim_whose_answer_is_unknown_advertises_the_credits_it_has() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    let while_unanswered = held.renewals();
    given_up(&mut held, after_the_first_try(CLAIM_REPLAY_WINDOW));

    assert_eq!(
        while_unanswered,
        vec![RegRenewal {
            reg_id,
            advertised_credits: 3
        }]
    );
    assert_eq!(
        held.renewals(),
        vec![RegRenewal {
            reg_id,
            advertised_credits: 3
        }]
    );
}

#[test]
fn the_unanswered_claim_of_a_registration_given_up_is_repeated_within_the_window_and_not_after() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let first = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");

    let inside = given_up(&mut held, after_the_first_try(just_inside_the_window()));
    let still_owed = pending(&mut held, &reg_id);
    let after = given_up(&mut held, after_the_first_try(CLAIM_REPLAY_WINDOW));

    assert_eq!(inside, Vec::new());
    assert_eq!(still_owed, Some(first.clone()));
    assert_eq!(after, vec![(reg_id, first.0)]);
    assert_eq!(held.unanswered_claims(), Vec::new());
    assert_eq!(
        held.pending_claim(&session(), &reg_id),
        Err(UnknownRegistration { reg_id }),
        "nothing is left of the registration, so nothing is repeated"
    );
    assert_eq!(held.claim_targets(), Vec::new());
}

fn always_woken(reg_id: RegId, op: &str) -> QueueWatch {
    let op: OpId = op.parse().expect("the test op is valid");
    let event = ostrel_backend::types::Event::Enqueued {
        op: op.clone(),
        group: ostrel_backend::types::QueueGroup::Unassigned,
    };
    let mut watch = QueueWatch::new(
        reg_id,
        "eu".parse().expect("the test group is valid"),
        vec![op],
        Vec::new(),
    );
    watch.reopened(Ok(Box::pin(futures_util::stream::repeat(event))));
    watch
}

const OP: &str = "acme.orders.v1.Orders/Create";

#[test]
fn registrations_that_always_have_a_call_queued_are_woken_in_turn_and_round_again() {
    use futures_util::FutureExt as _;

    let mut held = SessionRegistrations::default();
    let ids: Vec<RegId> = [
        "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01",
        "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e02",
        "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e03",
    ]
    .iter()
    .map(|id| id.parse().expect("the test registration id is valid"))
    .collect();
    for reg_id in &ids {
        held.hold(*reg_id, capacity(1));
        held.watch_queues(reg_id, always_woken(*reg_id, OP));
    }

    let woken: Vec<RegId> = (0..4)
        .map(|_| {
            held.next_wake()
                .now_or_never()
                .expect("a call is always queued")
        })
        .collect();

    assert_eq!(woken, vec![ids[0], ids[1], ids[2], ids[0]]);
}

#[test]
fn a_registration_that_alone_always_has_a_call_queued_is_woken_again_and_again() {
    use futures_util::FutureExt as _;

    let (mut held, reg_id) = holding(1);
    held.watch_queues(&reg_id, always_woken(reg_id, OP));

    let woken: Vec<RegId> = (0..3)
        .map(|_| {
            held.next_wake()
                .now_or_never()
                .expect("a call is always queued")
        })
        .collect();

    assert_eq!(woken, vec![reg_id, reg_id, reg_id]);
}

#[test]
fn a_registration_given_up_with_a_claim_unanswered_is_woken_by_no_queue() {
    use futures_util::FutureExt as _;

    let (mut held, reg_id) = holding(1);
    held.watch_queues(&reg_id, always_woken(reg_id, OP));
    held.grant_more(&reg_id, 1).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");

    assert_eq!(held.next_wake().now_or_never(), None);
}

fn continuation(text: &str) -> ClaimContinuation {
    ClaimContinuation::try_from(text).expect("the test continuation is not empty")
}

#[test]
fn a_new_claim_goes_on_from_the_continuation_the_last_claim_left_and_takes_every_credit() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");
    held.continue_from(&reg_id, Some(continuation("left-here")));

    let pending = held
        .pending_claim(&session(), &reg_id)
        .expect("the Session holds it")
        .expect("it has credits");

    assert_eq!(
        (pending.max.get(), pending.continuation),
        (3, Some(continuation("left-here")))
    );
}

#[test]
fn a_registration_without_credits_makes_no_claim_whatever_continuation_it_carries() {
    let (mut held, reg_id) = holding(4);
    held.continue_from(&reg_id, Some(continuation("left-here")));

    assert_eq!(held.pending_claim(&session(), &reg_id), Ok(None));
    assert_eq!(held.continuing_claims(), Vec::<RegId>::new());
}

#[test]
fn a_claim_whose_answer_is_unknown_is_repeated_with_its_own_continuation_and_not_the_carried_one() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.continue_from(&reg_id, Some(continuation("another")));
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        Some(continuation("first")),
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");

    let pending = held
        .pending_claim(&session(), &reg_id)
        .expect("the Session holds it")
        .expect("a claim is owed");

    assert_eq!(
        (pending.claim_id, pending.max.get(), pending.continuation),
        (
            held.claim_id(&session(), &reg_id)
                .expect("the Session holds it"),
            2,
            Some(continuation("first"))
        )
    );
}

#[test]
fn a_registration_continues_until_a_claim_reaches_the_end_and_a_claim_that_fails_drops_the_continuation()
 {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    assert_eq!(
        (held.is_continuing(&reg_id), held.continuing_claims()),
        (false, Vec::new())
    );

    held.continue_from(&reg_id, Some(continuation("left-here")));
    assert_eq!(
        (held.is_continuing(&reg_id), held.continuing_claims()),
        (true, vec![reg_id])
    );

    held.continue_from(&reg_id, None);
    assert_eq!(
        (held.is_continuing(&reg_id), held.continuing_claims()),
        (false, Vec::new()),
        "a claim that reached the end of every queue leaves nothing to go on from"
    );

    for failure in [
        BackendError::NotExecuted {
            source: "unreachable".into(),
        },
        BackendError::Invalid {
            detail: "the continuation names no queue".to_owned(),
        },
    ] {
        held.continue_from(&reg_id, Some(continuation("left-here")));
        held.claim_failed_asking_for(
            &reg_id,
            &failure,
            first_try(),
            None,
            credits_asked(&held, &reg_id),
        )
        .expect("the Session holds it");
        assert_eq!(
            (held.is_continuing(&reg_id), held.continuing_claims()),
            (false, Vec::new()),
            "{failure}: the continuation is tried once, so a refusal cannot loop"
        );
    }
}

#[test]
fn a_registration_that_owes_a_repeat_or_is_given_up_is_not_continued_by_its_turn() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.continue_from(&reg_id, Some(continuation("left-here")));
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        Some(continuation("first")),
        credits_asked(&held, &reg_id),
    )
    .expect("the Session holds it");
    assert_eq!(held.continuing_claims(), Vec::<RegId>::new());

    held.continue_from(&reg_id, Some(continuation("left-here")));
    held.release(&reg_id).expect("the Session holds it");
    assert_eq!(held.continuing_claims(), Vec::<RegId>::new());
}

fn max_of(asked: &(ClaimId, u32)) -> NonZeroU32 {
    NonZeroU32::new(asked.1).expect("a claim asks for at least one")
}

#[test]
fn a_lost_claim_is_repeated_for_the_credits_it_asked_for_though_the_responder_drained_while_it_was_in_flight()
 {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let asked = pending(&mut held, &reg_id).expect("it has credits");
    held.stop_credits();

    let was_unanswered = held
        .claim_failed_asking_for(&reg_id, &answer_lost(), first_try(), None, max_of(&asked))
        .expect("the Session holds it");

    assert!(!was_unanswered);
    assert_eq!(
        held.unanswered_claims(),
        vec![reg_id],
        "the Backend may have claimed what the claim asked for, so the answer is owed"
    );
    assert_eq!(pending(&mut held, &reg_id), Some(asked));
}

#[test]
fn a_lost_claim_that_the_credits_it_was_made_with_were_spent_since_is_still_owed_a_repeat_of_its_own_size()
 {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");
    let asked = pending(&mut held, &reg_id).expect("it has credits");
    held.stop_credits();
    held.grant_more(&reg_id, 1).expect("the Session holds it");

    held.claim_failed_asking_for(&reg_id, &answer_lost(), first_try(), None, max_of(&asked))
        .expect("the Session holds it");

    assert_eq!(pending(&mut held, &reg_id).map(|repeat| repeat.1), Some(3));
}

#[test]
fn a_claim_is_promised_every_credit_so_that_the_seat_takes_none_while_the_claim_is_in_flight() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");

    assert_eq!(pending(&mut held, &reg_id).map(|(_, max)| max), Some(3));

    assert!(
        !seat_takes_a_credit(&held, &reg_id),
        "the Backend may take all three for the claim"
    );
    assert_eq!(
        claimable(&held, &reg_id),
        3,
        "a credit promised to a claim is still held, and advertised"
    );
}

#[test]
fn a_credit_granted_while_a_claim_is_in_flight_is_the_seats_to_take() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    pending(&mut held, &reg_id).expect("it has credits");

    held.grant_more(&reg_id, 1).expect("the Session holds it");

    assert!(seat_takes_a_credit(&held, &reg_id));
    assert!(!seat_takes_a_credit(&held, &reg_id));
}

#[test]
fn a_claim_asks_for_no_credit_the_seat_took() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");
    assert!(seat_takes_a_credit(&held, &reg_id));

    assert_eq!(pending(&mut held, &reg_id).map(|(_, max)| max), Some(2));
}

#[test]
fn an_answered_claim_gives_back_the_credits_it_did_not_take_and_spends_the_rest() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 3).expect("the Session holds it");
    pending(&mut held, &reg_id).expect("it has credits");

    held.claimed(&reg_id, [attempt()])
        .expect("the Session holds it");

    assert_eq!(claimable(&held, &reg_id), 2);
    assert!(seat_takes_a_credit(&held, &reg_id));
    assert!(seat_takes_a_credit(&held, &reg_id));
    assert!(!seat_takes_a_credit(&held, &reg_id));
}

#[test]
fn a_claim_proven_not_made_gives_back_every_credit_it_was_promised() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let (_, max) = pending(&mut held, &reg_id).expect("it has credits");

    held.claim_failed_asking_for(
        &reg_id,
        &BackendError::NotExecuted {
            source: "connection refused".into(),
        },
        first_try(),
        None,
        NonZeroU32::new(max).expect("a claim asks for one at least"),
    )
    .expect("the Session holds it");

    assert!(seat_takes_a_credit(&held, &reg_id));
    assert!(seat_takes_a_credit(&held, &reg_id));
    assert!(!seat_takes_a_credit(&held, &reg_id));
}

#[test]
fn a_claim_whose_answer_is_unknown_keeps_its_promise_until_it_is_given_up() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let (_, max) = pending(&mut held, &reg_id).expect("it has credits");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        NonZeroU32::new(max).expect("a claim asks for one at least"),
    )
    .expect("the Session holds it");

    assert!(
        !seat_takes_a_credit(&held, &reg_id),
        "the Backend may have taken both"
    );
    given_up(&mut held, after_the_first_try(CLAIM_REPLAY_WINDOW));
    assert!(
        seat_takes_a_credit(&held, &reg_id),
        "what the given-up claim took is never delivered"
    );
}

#[test]
fn a_seats_credit_counts_against_the_capacity_until_its_invocation_is_booked() {
    let (mut held, reg_id) = holding(2);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    assert!(seat_takes_a_credit(&held, &reg_id));

    assert_eq!(
        held.grant_more(&reg_id, 1),
        Ok(Granted {
            credits: 1,
            refused: 1
        }),
        "the invocation on its way and the credit left fill the capacity"
    );
    assert_eq!(
        delivered_through_its_seat(&mut held, &reg_id, attempt()),
        LocalBooking::Booked
    );
    assert_eq!(
        held.grant_more(&reg_id, 1),
        Ok(Granted {
            credits: 1,
            refused: 1
        }),
        "booked, the invocation holds the capacity as an attempt in flight"
    );
}

#[test]
fn the_seat_of_a_registration_given_up_takes_no_credit() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    let credits = held.seat_credits(&reg_id).expect("the Session holds it");

    held.release(&reg_id).expect("the Session holds it");

    assert!(!credits.take_for_seat());
    assert!(held.seat_credits(&reg_id).is_none());
}

#[test]
fn the_seat_of_a_session_that_stopped_its_credits_takes_none() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");

    held.stop_credits();

    assert!(!seat_takes_a_credit(&held, &reg_id));
}

#[test]
fn a_registration_taken_again_after_its_release_gives_its_seat_fresh_credits() {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 2).expect("the Session holds it");
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        NonZeroU32::new(2).expect("two"),
    )
    .expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");

    held.hold(reg_id, capacity(4));
    held.grant_more(&reg_id, 1)
        .expect("the Session holds it again");

    assert!(seat_takes_a_credit(&held, &reg_id));
}

/// A registration given up and taken again under the same id, whose old seat had taken a credit for an invocation
/// still on its way: the ledger the invocation was paid from, and the Session holding the new registration with
/// `granted` credits.
fn taken_again_with(granted: u32) -> (SessionRegistrations, RegId, Arc<UnpromisedCredits>) {
    let (mut held, reg_id) = holding(4);
    held.grant_more(&reg_id, 1).expect("the Session holds it");
    assert!(seat_takes_a_credit(&held, &reg_id));
    let spent_from = held.seat_credits(&reg_id).expect("the Session holds it");
    held.release(&reg_id).expect("the Session holds it");
    held.hold(reg_id, capacity(4));
    if granted > 0 {
        held.grant_more(&reg_id, granted)
            .expect("the Session holds it again");
    }
    (held, reg_id, spent_from)
}

#[test]
fn an_invocation_paid_from_the_ledger_of_a_registration_taken_again_spends_a_credit_of_the_new_one()
{
    let (mut held, reg_id, spent_from) = taken_again_with(2);
    let running = attempt();

    assert_eq!(
        held.delivered_locally(&reg_id, running.clone(), &spent_from),
        LocalBooking::Booked
    );

    assert_eq!(claimable(&held, &reg_id), 1);
    assert!(held.holds_attempt(&running));
    assert_eq!(
        held.grant_more(&reg_id, 3),
        Ok(Granted {
            credits: 3,
            refused: 1
        }),
        "the invocation holds the capacity of the new registration"
    );
}

#[test]
fn an_invocation_paid_from_the_ledger_of_a_registration_taken_again_without_a_free_credit_is_not_booked()
 {
    let (mut held, reg_id, spent_from) = taken_again_with(0);
    let running = attempt();

    assert_eq!(
        held.delivered_locally(&reg_id, running.clone(), &spent_from),
        LocalBooking::Uncredited
    );

    assert!(!held.holds_attempt(&running));
    assert_eq!(claimable(&held, &reg_id), 0);
}

#[test]
fn an_invocation_paid_from_the_ledger_of_a_registration_taken_again_takes_no_credit_a_claim_was_promised()
 {
    let (mut held, reg_id, spent_from) = taken_again_with(1);
    pending(&mut held, &reg_id).expect("it has a credit");

    assert_eq!(
        held.delivered_locally(&reg_id, attempt(), &spent_from),
        LocalBooking::Uncredited
    );
}

/// A registration of capacity 8 whose claim, promised 4 credits, began and was not answered before the responder
/// gave the registration up and registered it again under the same id, then granted the new one `granted`.
fn taken_again_while_claiming(granted: u32) -> (SessionRegistrations, RegId) {
    let (mut held, reg_id) = holding(8);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    held.claim_began(&reg_id).expect("no claim is in flight");
    assert_eq!(pending(&mut held, &reg_id).map(|(_, max)| max), Some(4));
    held.release(&reg_id).expect("the Session holds it");
    held.hold(reg_id, capacity(8));
    if granted > 0 {
        held.grant_more(&reg_id, granted)
            .expect("the Session holds it again");
    }
    (held, reg_id)
}

#[test]
fn a_registration_taken_again_while_a_claim_of_the_one_given_up_is_in_flight_holds_only_the_credits_granted_to_it()
 {
    let (held, reg_id) = taken_again_while_claiming(1);

    assert_eq!(claimable(&held, &reg_id), 1);
}

#[test]
fn a_claim_of_a_registration_given_up_and_taken_again_spends_a_credit_of_the_new_one_for_what_it_took()
 {
    let (mut held, reg_id) = taken_again_while_claiming(1);
    let running = attempt();

    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");

    assert!(held.holds_attempt(&running));
    assert_eq!(
        claimable(&held, &reg_id),
        0,
        "the one credit granted to the new registration paid for the attempt, and the old promise is not its"
    );
}

#[test]
fn a_claim_of_a_registration_given_up_and_taken_again_books_no_more_than_the_new_one_has_credits_for()
 {
    let (mut held, reg_id) = taken_again_while_claiming(1);
    let (first, second) = (attempt(), attempt());

    held.claimed(&reg_id, [first.clone(), second.clone()])
        .expect("the Session holds it");

    assert!(held.holds_attempt(&first));
    assert!(
        !held.holds_attempt(&second),
        "no credit of the new registration paid for it: it is not delivered and its lease ends it"
    );
    assert_eq!(claimable(&held, &reg_id), 0);
}

#[test]
fn the_repeat_of_a_claim_whose_answer_was_lost_before_its_registration_was_taken_again_spends_a_credit_of_the_new_one()
 {
    let (mut held, reg_id) = holding(8);
    held.grant_more(&reg_id, 4).expect("the Session holds it");
    held.claim_began(&reg_id).expect("no claim is in flight");
    assert_eq!(pending(&mut held, &reg_id).map(|(_, max)| max), Some(4));
    held.claim_failed_asking_for(
        &reg_id,
        &answer_lost(),
        first_try(),
        None,
        NonZeroU32::new(4).expect("four is not zero"),
    )
    .expect("the Session holds it");
    held.claim_ended(&reg_id, ClaimOutcome::Failed);
    held.release(&reg_id).expect("the Session holds it");
    held.hold(reg_id, capacity(8));
    held.grant_more(&reg_id, 1)
        .expect("the Session holds it again");
    assert_eq!(
        pending(&mut held, &reg_id).map(|(_, max)| max),
        Some(4),
        "the repeat asks for what the lost claim asked for"
    );
    let running = attempt();

    held.claimed(&reg_id, [running.clone()])
        .expect("the Session holds it");

    assert!(held.holds_attempt(&running));
    assert_eq!(claimable(&held, &reg_id), 0);
}
