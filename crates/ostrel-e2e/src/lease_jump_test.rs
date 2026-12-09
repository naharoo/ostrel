use super::*;

const LEASE: Duration = Duration::from_mins(15);
const JUST_UNDER_THE_LEASE: Duration = Duration::from_micros(899_999_999);

#[test]
fn a_jump_under_the_lease_is_allowed() {
    assert_eq!(within_the_lease(JUST_UNDER_THE_LEASE, LEASE), Ok(()));
}

#[test]
fn a_jump_of_nothing_is_allowed() {
    assert_eq!(within_the_lease(Duration::ZERO, LEASE), Ok(()));
}

#[test]
fn a_jump_of_exactly_the_lease_is_refused() {
    assert_eq!(
        within_the_lease(LEASE, LEASE),
        Err(JumpPastTheLease {
            by: LEASE,
            lease: LEASE
        })
    );
}

#[test]
fn a_jump_past_the_lease_is_refused_and_the_refusal_names_the_way_to_cross_a_lease() {
    let refused = within_the_lease(LEASE + Duration::from_secs(1), LEASE)
        .expect_err("a jump past the lease is refused");

    assert_eq!(
        refused.to_string(),
        "a jump of 901s reaches the lease of 900s of every registration, those that must survive among them; \
         `advance_clock_past_the_lease` is the way to cross a lease"
    );
}
