use super::*;

#[test]
fn a_report_id_holds_the_number_it_was_made_from() {
    for number in [1, 42, u64::MAX] {
        let id = ReportId::from_nonzero(NonZeroU64::new(number).unwrap());

        assert_eq!(id.get(), number);
    }
}

#[test]
fn report_ids_of_one_number_are_equal_and_of_two_numbers_are_not() {
    let id = |number| ReportId::from_nonzero(NonZeroU64::new(number).unwrap());

    assert_eq!(id(7), id(7));
    assert_ne!(id(7), id(8));
}
