use super::*;

#[test]
fn a_sequence_a_bigint_holds_is_sent_as_it_is() {
    assert_eq!(expected_sequence(Seq::from(0)), 0);
    assert_eq!(expected_sequence(Seq::from(7)), 7);
    assert_eq!(
        expected_sequence(Seq::from(i64::MAX.unsigned_abs())),
        i64::MAX
    );
}

#[test]
fn a_sequence_beyond_what_a_bigint_holds_is_sent_as_the_largest_so_it_never_matches_a_smaller_one()
{
    assert_eq!(
        expected_sequence(Seq::from(i64::MAX.unsigned_abs() + 1)),
        i64::MAX
    );
    assert_eq!(expected_sequence(Seq::from(u64::MAX)), i64::MAX);
}
