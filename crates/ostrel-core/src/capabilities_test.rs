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

const PATTERNS: [ExchangePattern; 4] = [
    ExchangePattern::RequestResponse,
    ExchangePattern::RequestStream,
    ExchangePattern::StreamRequest,
    ExchangePattern::Channel,
];

#[test]
fn a_streaming_pattern_needs_streams_of_a_caller_and_of_a_responder() {
    for party in [Party::Caller, Party::Responder] {
        for pattern in &PATTERNS[1..] {
            assert_eq!(
                require_streams(StreamsCapability::NotListed, party, *pattern),
                Err(StreamsNotListed {
                    party,
                    exchange_pattern: *pattern
                }),
                "{party:?} {pattern:?}"
            );
            assert_eq!(
                require_streams(StreamsCapability::Listed, party, *pattern),
                Ok(()),
                "{party:?} {pattern:?}"
            );
        }
    }
}

#[test]
fn request_response_needs_no_capability_of_anyone() {
    for party in [Party::Caller, Party::Responder] {
        for streams in [StreamsCapability::Listed, StreamsCapability::NotListed] {
            assert_eq!(
                require_streams(streams, party, ExchangePattern::RequestResponse),
                Ok(()),
                "{party:?} {streams:?}"
            );
        }
    }
}

#[test]
fn the_refusal_names_the_pattern_the_party_and_the_capability() {
    assert_eq!(
        StreamsNotListed {
            party: Party::Caller,
            exchange_pattern: ExchangePattern::Channel,
        }
        .to_string(),
        "the CHANNEL exchange pattern needs the caller to list the streams capability"
    );
    assert_eq!(
        StreamsNotListed {
            party: Party::Responder,
            exchange_pattern: ExchangePattern::StreamRequest,
        }
        .to_string(),
        "the STREAM_REQUEST exchange pattern needs the responder to list the streams capability"
    );
}
