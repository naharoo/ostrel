use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

use super::*;

#[test]
fn a_call_takes_of_its_caller_the_frames_its_pattern_names() {
    for (pattern, takes) in [
        (ExchangePattern::Unspecified, Takes::Nothing),
        (ExchangePattern::RequestResponse, Takes::Nothing),
        (ExchangePattern::RequestStream, Takes::Credits),
        (ExchangePattern::StreamRequest, Takes::Items),
        (ExchangePattern::Channel, Takes::Both),
    ] {
        assert_eq!(Takes::of(pattern), takes, "{pattern:?}");
    }
}

#[test]
fn what_a_call_takes_is_read_as_items_and_as_credits_apart() {
    for (takes, items, credits) in [
        (Takes::Nothing, false, false),
        (Takes::Credits, false, true),
        (Takes::Items, true, false),
        (Takes::Both, true, true),
    ] {
        assert_eq!(
            (takes.items(), takes.credits()),
            (items, credits),
            "{takes:?}"
        );
    }
}

#[test]
fn a_call_with_no_stream_takes_nothing() {
    assert_eq!(Takes::of_stream(None), Takes::Nothing);
}
