use std::time::Duration;

use ostrel_backend::types::{QuotaReservation, QuotaTerms, Reserved};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{rate_check, slots_check, terms, ts};

const SECOND: i64 = 1_000_000;
const LEASE: Duration = Duration::from_secs(30);

fn slots(max: u32) -> QuotaTerms {
    terms(&slots_check("tenant-calls", "acme", max))
}

fn rate() -> QuotaTerms {
    terms(&rate_check("tenant-rate", "acme", 1.0, 1))
}

fn request() -> ostrel_backend::types::ReservationRequestId {
    ostrel_backend::types::ReservationRequestId::new("test", 0)
}

fn ask(terms: &QuotaTerms, holder: CallId) -> QuotaReservation {
    QuotaReservation {
        terms: terms.clone(),
        holder,
        request: ostrel_backend::types::ReservationRequestId::new("test", 0),
        lease: LEASE,
    }
}

fn reserve(
    state: &mut ReservationsState,
    quotas: &mut QuotasState,
    terms: &QuotaTerms,
    holder: CallId,
    at: i64,
) -> Reserved {
    state.reserve(quotas, &ask(terms, holder), ts(at)).unwrap()
}

fn taken() -> Reserved {
    Reserved::Taken
}

fn full(confirmed_holders: Vec<CallId>, lapsed_holders: Vec<CallId>) -> Reserved {
    Reserved::Refused {
        retry_after: Duration::ZERO,
        confirmed_holders,
        lapsed_holders,
    }
}

#[test]
fn a_slot_is_taken_until_the_quota_is_full() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b, c) = (CallId::generate(), CallId::generate(), CallId::generate());

    assert_eq!(reserve(&mut state, &mut quotas, &slots(2), a, 0), taken());
    assert_eq!(reserve(&mut state, &mut quotas, &slots(2), b, 0), taken());
    assert_eq!(
        reserve(&mut state, &mut quotas, &slots(2), c, 0),
        full(Vec::new(), Vec::new()),
        "unconfirmed places are not named, only a confirmed one can be freed by the end of its call"
    );
}

#[test]
fn a_holder_that_asks_again_keeps_its_one_place() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());

    for _ in 0..3 {
        assert_eq!(reserve(&mut state, &mut quotas, &slots(1), a, 0), taken());
    }
    assert_eq!(
        reserve(&mut state, &mut quotas, &slots(1), b, 0),
        full(Vec::new(), Vec::new())
    );
}

#[test]
fn a_confirmed_place_is_named_to_the_caller_and_does_not_lapse() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());
    let quota = slots(1);
    reserve(&mut state, &mut quotas, &quota, a, 0);
    state.confirm(&quota.key_hash(), &a);

    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 1_000 * SECOND),
        full(vec![a], Vec::new()),
        "long after the lease, the place of a confirmed holder is still held and named"
    );
}

#[test]
fn an_unconfirmed_place_is_named_as_lapsed_exactly_at_its_lease_and_is_freed_only_by_a_release() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());
    let quota = slots(1);
    reserve(&mut state, &mut quotas, &quota, a, 0);

    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 30 * SECOND - 1),
        full(Vec::new(), Vec::new()),
        "one microsecond before the lease ends the place is held and nobody is asked about it"
    );
    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 30 * SECOND),
        full(Vec::new(), vec![a]),
        "at the lease's end the place is named, and still held: the shard cannot see whether the call exists"
    );
    assert!(state.release(&mut quotas, &quota.key_hash(), &a, &request()));
    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 30 * SECOND),
        taken()
    );
}

#[test]
fn a_lapsed_place_that_is_confirmed_by_the_caller_stays_and_is_no_longer_named() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());
    let quota = slots(1);
    reserve(&mut state, &mut quotas, &quota, a, 0);
    state.confirm(&quota.key_hash(), &a);

    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 31 * SECOND),
        full(vec![a], Vec::new())
    );
}

#[test]
fn a_released_slot_is_free_and_releasing_again_changes_nothing() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());
    let quota = slots(1);
    reserve(&mut state, &mut quotas, &quota, a, 0);

    assert!(state.release(&mut quotas, &quota.key_hash(), &a, &request()));
    assert!(
        !state.release(&mut quotas, &quota.key_hash(), &a, &request()),
        "a second release finds nothing to free and says so"
    );

    assert_eq!(reserve(&mut state, &mut quotas, &quota, b, 0), taken());
}

#[test]
fn a_rate_is_consumed_once_per_holder_and_refuses_the_next_with_the_time_to_wait() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());

    assert_eq!(reserve(&mut state, &mut quotas, &rate(), a, 0), taken());
    assert_eq!(
        reserve(&mut state, &mut quotas, &rate(), a, 0),
        taken(),
        "the holder asking again consumes nothing more"
    );
    assert_eq!(
        reserve(&mut state, &mut quotas, &rate(), b, 0),
        Reserved::Refused {
            retry_after: Duration::from_secs(1),
            confirmed_holders: Vec::new(),
            lapsed_holders: Vec::new(),
        }
    );
}

#[test]
fn a_released_rate_goes_back_to_where_it_stood_only_if_nobody_consumed_it_since() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b, c) = (CallId::generate(), CallId::generate(), CallId::generate());
    let quota = rate();
    reserve(&mut state, &mut quotas, &quota, a, 0);
    state.release(&mut quotas, &quota.key_hash(), &a, &request());
    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 0),
        taken(),
        "the rate the released holder consumed is whole again"
    );

    state.release(&mut quotas, &quota.key_hash(), &b, &request());
    reserve(&mut state, &mut quotas, &quota, c, 0);
    state.release(&mut quotas, &quota.key_hash(), &b, &request());
    assert!(
        matches!(
            reserve(&mut state, &mut quotas, &quota, a, 0),
            Reserved::Refused { .. }
        ),
        "a holder that was released already restores nothing, so the later holder's consumption stands"
    );
}

#[test]
fn a_confirmed_rate_is_not_given_back() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());
    let quota = rate();
    reserve(&mut state, &mut quotas, &quota, a, 0);
    state.confirm(&quota.key_hash(), &a);

    state.release(&mut quotas, &quota.key_hash(), &a, &request());

    assert!(matches!(
        reserve(&mut state, &mut quotas, &quota, b, 0),
        Reserved::Refused { .. }
    ));
}

#[test]
fn a_lease_beyond_backend_time_is_refused() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let request = QuotaReservation {
        terms: slots(1),
        holder: CallId::generate(),
        request: ostrel_backend::types::ReservationRequestId::new("test", 0),
        lease: Duration::MAX,
    };

    assert!(state.reserve(&mut quotas, &request, ts(0)).is_err());
}

#[test]
fn a_release_delivered_twice_gives_up_one_claim_and_leaves_the_claim_of_another_request() {
    use ostrel_backend::types::ReservationRequestId;
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let (a, b) = (CallId::generate(), CallId::generate());
    let quota = slots(1);
    let (first, second) = (
        ReservationRequestId::new("router", 1),
        ReservationRequestId::new("router", 2),
    );
    for request in [&first, &second] {
        let asking = QuotaReservation {
            request: request.clone(),
            ..ask(&quota, a)
        };
        assert_eq!(state.reserve(&mut quotas, &asking, ts(0)).unwrap(), taken());
    }

    assert!(!state.release(&mut quotas, &quota.key_hash(), &a, &first));
    assert!(
        !state.release(&mut quotas, &quota.key_hash(), &a, &first),
        "the second delivery of the release of the first request frees nothing"
    );

    assert_eq!(
        reserve(&mut state, &mut quotas, &quota, b, 0),
        full(Vec::new(), Vec::new()),
        "the second request still claims the place"
    );
    assert!(state.release(&mut quotas, &quota.key_hash(), &a, &second));
}

#[test]
fn a_reservation_delivered_twice_is_one_claim() {
    let (mut state, mut quotas) = (ReservationsState::default(), QuotasState::default());
    let a = CallId::generate();
    let quota = slots(1);
    reserve(&mut state, &mut quotas, &quota, a, 0);
    reserve(&mut state, &mut quotas, &quota, a, 0);

    assert!(
        state.release(&mut quotas, &quota.key_hash(), &a, &request()),
        "one release gives up the claim the request made however often it asked"
    );
}
