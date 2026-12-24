use super::*;

const WIRED: &str = include_str!("mod.rs");

#[test]
fn a_backend_that_publishes_nothing_skips_the_tests_that_subscribe_and_runs_the_rest() {
    for test in NEED_A_SUBSCRIPTION {
        assert!(skips(false, test), "{test}");
    }
    assert!(!skips(false, "f1_now_is_monotonic_non_decreasing"));
}

#[test]
fn a_backend_that_publishes_notifications_skips_nothing() {
    for test in NEED_A_SUBSCRIPTION {
        assert!(!skips(true, test), "{test}");
    }
}

#[test]
fn the_tests_that_subscribe_are_fifty_five_and_every_one_is_a_test_of_the_catalogue() {
    assert_eq!(NEED_A_SUBSCRIPTION.len(), 55);
    let mut sorted = NEED_A_SUBSCRIPTION.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 55, "a name is listed twice");
    for test in NEED_A_SUBSCRIPTION {
        assert!(
            WIRED.contains(&format!("            {test},\n")),
            "{test} is not wired by the full arm"
        );
    }
}
