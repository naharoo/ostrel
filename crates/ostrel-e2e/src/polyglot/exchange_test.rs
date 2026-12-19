use super::*;

use ostrel_contract_fixtures::example_contract::{Feed, Notices, Orders};

#[test]
fn every_exchange_of_the_matrix_is_listed_once() {
    let mut listed = Exchange::ALL.to_vec();
    listed.sort_unstable();
    listed.dedup();

    assert_eq!(listed.len(), Exchange::ALL.len());
    assert_eq!(
        Exchange::ALL,
        [
            Exchange::RequestResponse,
            Exchange::RequestStream,
            Exchange::StreamRequest,
            Exchange::Channel,
            Exchange::Broadcast,
        ]
    );
}

#[test]
fn every_exchange_is_called_through_an_op_of_the_example_contract() {
    assert_eq!(Exchange::RequestResponse.op(), Orders::CREATE);
    assert_eq!(Exchange::RequestStream.op(), Feed::WATCH);
    assert_eq!(Exchange::StreamRequest.op(), Feed::SYNC);
    assert_eq!(Exchange::Channel.op(), Feed::CHAT);
    assert_eq!(Exchange::Broadcast.op(), Notices::ANNOUNCE);
}

#[test]
fn an_exchange_is_written_as_its_slug_and_read_back_from_it() {
    assert_eq!(Exchange::RequestResponse.to_string(), "request-response");
    assert_eq!(Exchange::RequestStream.to_string(), "request-stream");
    assert_eq!(Exchange::StreamRequest.to_string(), "stream-request");
    assert_eq!(Exchange::Channel.to_string(), "channel");
    assert_eq!(Exchange::Broadcast.to_string(), "broadcast");
    for exchange in Exchange::ALL {
        assert_eq!(Exchange::read(&exchange.to_string()), Ok(exchange));
    }
}

#[test]
fn a_word_that_is_no_exchange_is_refused() {
    assert_eq!(
        Exchange::read("duplex").unwrap_err().to_string(),
        "`duplex` is no exchange of the matrix"
    );
    assert_eq!(
        Exchange::read("Channel").unwrap_err().to_string(),
        "`Channel` is no exchange of the matrix"
    );
    assert_eq!(
        Exchange::read("").unwrap_err().to_string(),
        "`` is no exchange of the matrix"
    );
}
