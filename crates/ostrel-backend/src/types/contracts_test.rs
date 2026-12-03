use super::*;

#[test]
fn the_sequence_starts_at_zero_before_any_change() {
    assert_eq!(Seq::ZERO.get(), 0);
    assert_eq!(Seq::default(), Seq::ZERO);
}

#[test]
fn every_sequence_number_is_a_sequence() {
    assert_eq!(Seq::from(42).get(), 42);
}

#[test]
fn the_next_sequence_is_one_more() {
    assert_eq!(Seq::ZERO.next(), Ok(Seq::from(1)));
    assert_eq!(Seq::from(41).next(), Ok(Seq::from(42)));
}

#[test]
fn the_largest_sequence_has_no_next() {
    assert_eq!(Seq::from(u64::MAX).next(), Err(SeqError::Exhausted));
}

#[test]
fn sequences_order_by_value_and_display_as_their_number() {
    assert!(Seq::from(1) < Seq::from(2));
    assert_eq!(Seq::from(7).to_string(), "7");
}

#[test]
fn an_exhausted_sequence_says_so() {
    assert_eq!(
        SeqError::Exhausted.to_string(),
        "the contracts change sequence is exhausted"
    );
}

#[test]
fn revision_numbers_start_at_1() {
    assert_eq!(RevisionNumber::FIRST.get(), 1);
    assert_eq!(RevisionNumber::try_from(1), Ok(RevisionNumber::FIRST));
}

#[test]
fn a_revision_number_of_0_is_rejected() {
    assert_eq!(RevisionNumber::try_from(0), Err(RevisionNumberError::Zero));
    assert_eq!(
        RevisionNumberError::Zero.to_string(),
        "revision numbers start at 1"
    );
}

#[test]
fn any_positive_revision_number_is_accepted() {
    assert_eq!(
        RevisionNumber::try_from(u32::MAX).map(RevisionNumber::get),
        Ok(u32::MAX)
    );
}

#[test]
fn the_next_revision_number_is_one_more() {
    assert_eq!(RevisionNumber::FIRST.next(), RevisionNumber::try_from(2));
}

#[test]
fn the_largest_revision_number_has_no_next() {
    let largest = RevisionNumber::try_from(u32::MAX).unwrap();

    assert_eq!(largest.next(), Err(RevisionNumberError::Exhausted));
    assert_eq!(
        RevisionNumberError::Exhausted.to_string(),
        "the revision numbers of the contract are exhausted"
    );
}

#[test]
fn revision_numbers_order_by_value_and_display_as_their_number() {
    assert!(RevisionNumber::FIRST < RevisionNumber::try_from(2).unwrap());
    assert_eq!(RevisionNumber::try_from(12).unwrap().to_string(), "12");
}
