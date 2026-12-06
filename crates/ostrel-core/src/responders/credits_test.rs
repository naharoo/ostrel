use ostrel_config::CapsConfig;
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId};

use super::*;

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
