use super::*;

fn detail(error: &BackendError) -> String {
    let BackendError::Internal { source } = error else {
        panic!("{error:?}");
    };
    source.to_string()
}

#[test]
fn a_number_that_fits_is_read_as_the_type_it_was_stored_as() {
    assert_eq!(within::<u32>(4_294_967_295, "f").unwrap(), u32::MAX);
    assert_eq!(within::<u64>(0, "f").unwrap(), 0);
}

#[test]
fn a_number_out_of_range_is_an_unexpected_reply_naming_the_function() {
    let beyond = within::<u32>(4_294_967_296, "revisions_of").unwrap_err();
    let negative = within::<u64>(-1, "contracts_since").unwrap_err();

    assert_eq!(
        detail(&beyond),
        "Postgres answered revisions_of with something other than a number in range"
    );
    assert_eq!(
        detail(&negative),
        "Postgres answered contracts_since with something other than a number in range"
    );
}

#[test]
fn stored_text_is_parsed_as_the_type_that_wrote_it_and_other_text_is_refused() {
    let number: u16 = parse_stored("42", "f").unwrap();
    let refused = parse_stored::<u16>("forty-two", "members_of").unwrap_err();

    assert_eq!(number, 42);
    assert_eq!(
        detail(&refused),
        "Postgres answered members_of with something other than text of the type that was stored"
    );
}
