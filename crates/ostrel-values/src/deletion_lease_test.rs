use std::time::Duration;

use super::{DELETION_OPS_BUDGET, MAX_CLOSURE_LEASE, SCAN_PAGES_PER_OP, deletion_lease};

const TWO_SECONDS: Duration = Duration::from_secs(2);

#[test]
fn the_lease_covers_every_command_a_deletion_sends_before_its_write() {
    assert_eq!(
        deletion_lease(TWO_SECONDS, 4, 3),
        Some(TWO_SECONDS * (2 * (4 * (3 * SCAN_PAGES_PER_OP + 2) + 1)))
    );
}

#[test]
fn a_deletion_that_cannot_be_bounded_by_the_longest_lease_has_none() {
    assert_eq!(deletion_lease(Duration::from_secs(600), 4, 3), None);
}

#[test]
fn the_budget_of_ops_fits_the_default_command_timeout_on_four_shards() {
    let lease = deletion_lease(TWO_SECONDS, 4, DELETION_OPS_BUDGET).unwrap();

    assert!(lease <= MAX_CLOSURE_LEASE);
}

#[test]
fn a_count_that_overflows_has_no_lease() {
    assert_eq!(deletion_lease(TWO_SECONDS, u16::MAX, usize::MAX), None);
}
