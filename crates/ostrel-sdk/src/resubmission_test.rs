use std::io;
use std::sync::Arc;

use tonic::{Code, Status};

use super::*;
use crate::test_support::never_written;

#[test]
fn a_connection_that_could_not_be_made_proves_the_request_was_never_written() {
    assert!(proves_never_written(&never_written()));
}

#[test]
fn a_status_the_node_wrote_proves_nothing_whatever_its_code() {
    for code in [
        Code::Unavailable,
        Code::Cancelled,
        Code::Unknown,
        Code::Internal,
    ] {
        assert!(
            !proves_never_written(&Status::new(code, "the node answered this status")),
            "{code:?} written by a node says the node may have run the call"
        );
    }
}

#[test]
fn an_io_error_of_the_connection_proves_nothing() {
    let mut broken = Status::unavailable("the connection broke");
    broken.set_source(Arc::new(io::Error::from(io::ErrorKind::BrokenPipe)));

    assert!(
        !proves_never_written(&broken),
        "a pipe that broke may have carried the request"
    );
}

#[derive(Debug, thiserror::Error)]
#[error("a layer between the channel and the connector")]
struct Layer(#[source] tonic::ConnectError);

#[test]
fn a_connect_error_deeper_in_the_chain_is_found() {
    let mut wrapped = Status::unavailable("the connection could not be made");
    wrapped.set_source(Arc::new(Layer(tonic::ConnectError(Box::new(
        io::Error::from(io::ErrorKind::ConnectionRefused),
    )))));

    assert!(proves_never_written(&wrapped));
}
