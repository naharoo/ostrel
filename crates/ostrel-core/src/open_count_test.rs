use super::*;

#[test]
fn a_count_that_nothing_entered_is_zero() {
    assert_eq!(OpenCount::default().current(), 0);
}

#[test]
fn every_guard_counts_one_until_it_is_dropped() {
    let count = OpenCount::default();

    let first = count.enter();
    let second = count.enter();
    assert_eq!(count.current(), 2);

    drop(first);
    assert_eq!(count.current(), 1);
    drop(second);
    assert_eq!(count.current(), 0);
}

#[test]
fn a_clone_of_a_count_counts_into_the_same_gauge() {
    let count = OpenCount::default();
    let clone = count.clone();

    let held = clone.enter();

    assert_eq!(count.current(), 1);
    drop(held);
    assert_eq!(count.current(), 0);
}

#[test]
fn a_guard_that_unwinds_with_a_panic_counts_out() {
    let count = OpenCount::default();
    let inside = count.clone();

    let panicked = std::panic::catch_unwind(move || {
        let _held = inside.enter();
        panic!("an owner that fails");
    });

    assert!(panicked.is_err());
    assert_eq!(count.current(), 0);
}
