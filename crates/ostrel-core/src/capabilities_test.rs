use super::*;

#[test]
fn a_client_that_lists_streams_has_the_capability() {
    assert_eq!(
        StreamsCapability::listed_if(true),
        StreamsCapability::Listed
    );
}

#[test]
fn a_client_that_does_not_list_streams_has_not() {
    assert_eq!(
        StreamsCapability::listed_if(false),
        StreamsCapability::NotListed
    );
}

#[test]
fn a_client_whose_capabilities_are_not_read_does_not_list_streams() {
    assert_eq!(StreamsCapability::default(), StreamsCapability::NotListed);
}

#[test]
fn the_capability_is_named_streams() {
    assert_eq!(STREAMS, "streams");
}
