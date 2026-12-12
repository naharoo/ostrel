use super::*;

#[test]
fn an_item_is_taken_when_one_item_and_its_bytes_are_left_and_both_are_used() {
    let mut credit = Credit::new(2, 10);

    assert!(credit.try_take(4));

    assert_eq!(credit, Credit::new(1, 6));
}

#[test]
fn an_item_of_exactly_the_bytes_left_is_taken_and_one_byte_more_is_not() {
    let mut credit = Credit::new(2, 5);
    assert!(!credit.try_take(6));
    assert_eq!(credit, Credit::new(2, 5), "a refused take uses nothing");

    assert!(credit.try_take(5));

    assert_eq!(credit, Credit::new(1, 0));
}

#[test]
fn an_item_is_refused_when_no_item_is_left_whatever_the_bytes() {
    let mut credit = Credit::new(0, 1_000);

    assert!(!credit.try_take(1));
    assert_eq!(credit, Credit::new(0, 1_000));
}

#[test]
fn an_empty_item_costs_one_item_and_no_bytes() {
    let mut credit = Credit::new(1, 0);

    assert!(credit.try_take(0));

    assert_eq!(credit, Credit::new(0, 0));
    assert!(!credit.try_take(0));
}

#[test]
fn what_the_node_grants_is_added_to_what_is_left() {
    let mut credit = Credit::new(1, 2);

    credit.add(3, 40);

    assert_eq!(credit, Credit::new(4, 42));
}

#[test]
fn a_grant_that_overflows_saturates_instead_of_wrapping() {
    let mut credit = Credit::new(1, u64::MAX - 1);

    credit.add(u32::MAX, 5);

    assert_eq!(
        credit,
        Credit {
            items: u64::from(u32::MAX) + 1,
            bytes: u64::MAX
        }
    );
    credit.add(0, 1);
    assert_eq!(credit.bytes, u64::MAX);
}

#[test]
fn a_grant_that_arrives_after_a_refusal_makes_the_same_item_fit() {
    let mut credit = Credit::new(1, 3);
    assert!(!credit.try_take(8));

    credit.add(0, 5);

    assert!(credit.try_take(8));
}
